//! Small, non-evaluating reader for the inline subset shared by the ribbon,
//! the selection pane and the Office bridge. Unrecognised calls stay opaque.
use super::*;

pub const COLORS: [(&str, u32); 12] = [
    ("dk1", 0x232f3a),
    ("lt1", 0xffffff),
    ("dk2", 0x173755),
    ("lt2", 0xf2f2f2),
    ("accent1", 0x006666),
    ("accent2", 0x7030a0),
    ("accent3", 0xc55a11),
    ("accent4", 0x548235),
    ("accent5", 0x4472c4),
    ("accent6", 0xbf9000),
    ("hlink", 0x0563c1),
    ("folHlink", 0x954f72),
];
pub const UP: u32 = 0xc00000;
pub const DOWN: u32 = 0x0070c0;
pub fn roles() -> [(&'static str, i32, u32, bool); 9] {
    [
        (tr!("deck-title"), 30, 0x173755, true),
        (tr!("deck-conclusion"), 26, 0x006666, true),
        (tr!("deck-point"), 22, 0x006666, true),
        (tr!("deck-heading"), 20, 0x173755, true),
        (tr!("deck-item"), 18, 0x173755, true),
        (tr!("deck-body"), 17, 0x232f3a, false),
        (tr!("deck-value"), 16, 0x232f3a, false),
        (tr!("deck-extra"), 13, 0x595959, false),
        (tr!("deck-source"), 11, 0x595959, false),
    ]
}
pub fn components(c: u32) -> String {
    format!("{},{},{}", c >> 16, (c >> 8) & 255, c & 255)
}
pub fn color(t: &str) -> Option<u32> {
    let t = t.trim();
    if !t.contains(',') {
        let t = t.strip_prefix('#').unwrap_or(t);
        if t.len() != 6 || !t.bytes().all(|x| x.is_ascii_hexdigit()) {
            return None;
        }
        return u32::from_str_radix(t, 16).ok();
    }
    let mut parts = t.split(',');
    let mut n = 0;
    for _ in 0..3 {
        n = n * 256 + parts.next()?.trim().parse::<u8>().ok()? as u32
    }
    parts.next().is_none().then_some(n)
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Face {
    pub pt: i32,
    pub ink: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    pub sans: bool,
    pub link: Option<(bool, String)>,
    pub fill: Option<u32>,
}
impl Face {
    pub fn body() -> Self {
        Self {
            pt: 18,
            ..Default::default()
        }
    }
    pub fn family(&self) -> &'static str {
        if self.bold {
            tr!("deck-sans-bold")
        } else if self.sans {
            tr!("deck-sans")
        } else {
            tr!("deck-serif")
        }
    }
}
#[derive(Clone, Debug)]
pub struct Run {
    pub text: String,
    pub face: Face,
}
#[derive(Clone, Debug)]
pub struct Cell {
    pub width: i32,
    pub align: String,
    pub span: Span,
    pub body: Span,
    pub runs: Vec<Run>,
}
#[derive(Default, Clone, Debug)]
pub struct Content {
    pub runs: Vec<Run>,
    pub cells: Vec<Cell>,
    pub unknown: bool,
    pub math: bool,
}
fn call(s: &str) -> Option<(&str, &str, Span)> {
    let open = s.strip_prefix('\\')?.find('[')? + 1;
    let tag = s.get(1..open)?;
    let (key, param) = if let Some((k, v)) = tag.split_once('(') {
        (k, v.strip_suffix(')')?)
    } else {
        (tag, "")
    };
    if key.is_empty() || !key.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    Some((key, param, open + 1..matching(s, open, '[', ']')?))
}
fn definition<'a>(s: &'a str, k: &str) -> Option<&'a str> {
    let head = s.split_once("\n...")?.0;
    head.lines().find_map(|l| {
        l.trim()
            .strip_prefix("my ")?
            .strip_prefix(k)?
            .strip_prefix('(')?
            .split_once(" = ")
            .map(|p| p.1)
    })
}
fn paint(s: &str, key: &str, arg: &str, f: &mut Face) -> bool {
    match key {
        "strong" => f.bold = true,
        "textit" | "emph" => f.italic = true,
        "sans_serif" => f.sans = true,
        "textnormal" => {
            f.bold = false;
            f.sans = false;
            f.italic = false
        }
        "underline" => f.under = true,
        "strike" => f.strike = true,
        "size" => {
            if let Ok(n @ 1..=256) = arg.parse() {
                f.pt = n
            } else {
                return false;
            }
        }
        "textcolor" => f.ink = color(arg),
        "colorbox" => f.fill = color(arg.trim_matches(['(', ')'])),
        "link" | "jump" | "link_to" => {
            f.link = Some((key != "link", arg.trim_matches('"').to_owned()))
        }
        _ => {
            if let Some(c) = alias_color(s, key) {
                f.ink = Some(c)
            } else {
                return false;
            }
        }
    }
    true
}
pub fn alias_color(s: &str, key: &str) -> Option<u32> {
    let arg = definition(s, key)?
        .strip_prefix("textcolor(")?
        .split_once(",d)")?
        .0;
    color(arg)
}
fn column(s: &str, key: &str, arg: &str) -> Option<(i32, String)> {
    let arg = if key == "inline_box" {
        arg
    } else {
        definition(s, key)?.strip_prefix("inline_box(")?
    };
    let w = arg
        .split_once("width=")?
        .1
        .split([',', ')'])
        .next()?
        .parse::<f32>()
        .ok()?
        .round() as i32;
    let align = if arg.contains("\"left\"") {
        "left"
    } else if arg.contains("\"right\"") {
        "right"
    } else {
        "center"
    };
    (1..=8192).contains(&w).then_some((w, align.into()))
}
impl Content {
    pub fn parse(s: &str, b: &str) -> Self {
        let mut t = Self::default();
        t.walk(s, b, 0, Face::body(), 0);
        t
    }
    pub fn plain(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
    pub fn face(&self) -> Face {
        self.runs
            .first()
            .map(|r| r.face.clone())
            .unwrap_or_else(Face::body)
    }
    pub fn lines(&self) -> (f32, i32) {
        let (mut line, mut width, mut height, mut size) = (0f32, 0f32, 0, 0);
        for r in &self.runs {
            for c in r.text.chars() {
                if c == '\n' {
                    height += size.max(20) + 6;
                    size = 0;
                    line = 0.;
                    continue;
                }
                size = size.max(r.face.pt);
                line += r.face.pt as f32
                    * match c {
                        ' ' | '.' | ',' | 'i' | 'l' | '!' => 0.35,
                        'A'..='Z' | 'm' | 'w' => 0.8,
                        '0'..='9' => 0.6,
                        c if c.is_ascii() => 0.58,
                        _ => 1.01,
                    };
                width = width.max(line);
            }
        }
        (width, height + size.max(12) + 6)
    }
    fn walk(&mut self, s: &str, b: &str, base: usize, f: Face, level: usize) {
        if level > 40 {
            self.unknown = true;
            return;
        }
        let mut pos = 0;
        while pos < b.len() {
            let t = &b[pos..];
            if let Some((key, arg, span)) = call(t) {
                let mut g = f.clone();
                if let Some((width, align)) = column(s, key, arg) {
                    let n = self.runs.len();
                    self.walk(s, &t[span.clone()], base + pos + span.start, g, level + 1);
                    self.cells.push(Cell {
                        width,
                        align,
                        span: base + pos..base + pos + span.end + 1,
                        body: base + pos + span.start..base + pos + span.end,
                        runs: self.runs[n..].to_vec(),
                    });
                } else {
                    if !paint(s, key, arg, &mut g) {
                        self.unknown = true
                    }
                    self.walk(s, &t[span.clone()], base + pos + span.start, g, level + 1)
                }
                pos += span.end + 1;
                continue;
            }
            let (text, n) = if t.starts_with("\\newline()") {
                ("\n".into(), 10)
            } else if let Some(eq) = t
                .strip_prefix('$')
                .and_then(|x| x.split_once('$').map(|v| v.0))
            {
                self.math = true;
                let val = match eq.split_whitespace().collect::<String>().as_str() {
                    "\"log\"_2\"FC\"" => "log₂FC".into(),
                    "\"IC\"_(50)" => "IC₅₀".into(),
                    _ => {
                        self.unknown = true;
                        eq.trim().to_owned()
                    }
                };
                (val, eq.len() + 2)
            } else {
                let n = t.find(['\\', '$']).unwrap_or(t.len());
                if n == 0 {
                    self.unknown = true;
                    pos += 1;
                    continue;
                }
                (t[..n].to_owned(), n)
            };
            self.runs.push(Run {
                text,
                face: f.clone(),
            });
            pos += n
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Change {
    Point(i32),
    Delta(i32),
    Ink(u32),
    Fill(u32),
    Toggle(&'static str),
    Role(usize),
    Family(bool),
    Clear,
    Justify(&'static str),
}
fn apply_tag(s: &str, raw: &str, op: Change, width: i32) -> Option<String> {
    use Change::*;
    if let Role(i) = op {
        let (_, pt, c, b) = *roles().get(i)?;
        let clean = apply_tag(s, raw, Clear, width)?;
        let body = if b {
            format!("\\strong[{clean}]")
        } else {
            clean
        };
        return Some(format!(
            "\\size({pt})[\\textcolor({})[{body}]]",
            components(c)
        ));
    }
    let op = if let Delta(d) = op {
        Point((Content::parse(s, raw).face().pt + d).clamp(6, 96))
    } else {
        op
    };
    let mut b = raw;
    let mut open = String::new();
    let mut tail = String::new();
    let mut toggle = false;
    while let Some((key, arg, inner)) = call(b) {
        if inner.end + 1 != b.len() {
            break;
        }
        let is_color = key == "textcolor" || alias_color(s, key).is_some();
        let is_face = matches!(
            key,
            "strong" | "textit" | "textnormal" | "sans_serif" | "emph"
        );
        let drop = match op {
            Point(_) => key == "size",
            Ink(_) => is_color,
            Fill(_) => key == "colorbox",
            Family(_) => is_face,
            Toggle(k) => key == k,
            Clear => {
                is_face || is_color || matches!(key, "size" | "underline" | "strike" | "colorbox")
            }
            Justify(_) => key == "inline_box",
            _ => false,
        };
        if drop {
            toggle = true
        } else {
            if !is_face
                && !is_color
                && !matches!(
                    key,
                    "size"
                        | "underline"
                        | "strike"
                        | "colorbox"
                        | "jump"
                        | "link"
                        | "link_to"
                        | "inline_box"
                )
                && column(s, key, arg).is_none()
            {
                break;
            }
            open += &b[..inner.start];
            tail.push(']');
        }
        b = &b[inner];
    }
    let tag = match op {
        Point(p @ 6..=96) => format!("size({p})"),
        Ink(c) => format!("textcolor({})", components(c)),
        Fill(c) => format!("colorbox(({}))", components(c)),
        Toggle(k) if !toggle => k.into(),
        Family(true) => "sans_serif".into(),
        Family(false) => "textnormal".into(),
        Justify(a) => format!("inline_box(width={}.0,align=\"{a}\")", (width - 2).max(1)),
        Clear | Toggle(_) => return Some(format!("{open}{b}{tail}")),
        _ => return None,
    };
    Some(format!("{open}\\{tag}[{b}]{tail}"))
}
// A text selection may be inside nested styles or contain complete spans,
// but must never alter the parameters of a call, link target, or formula.
fn text_boundary(b: &str, at: usize) -> bool {
    let mut pos = 0;
    while pos < at {
        let t = &b[pos..];
        if let Some((_, _, inner)) = call(t) {
            if at < pos + inner.start {
                return false;
            }
            pos += if at <= pos + inner.end {
                inner.start
            } else {
                inner.end + 1
            };
        } else if let Some(rest) = t.strip_prefix('$') {
            let Some(end) = rest.find('$') else {
                return false;
            };
            pos += end + 2;
        } else if t.starts_with("\\newline()") {
            pos += 10
        } else if t.starts_with('\\') {
            return false;
        } else {
            pos += t.chars().next().unwrap().len_utf8();
        }
    }
    at == pos
}
pub fn change(s: &str, b: &str, part: Option<Span>, op: Change, width: i32) -> Option<String> {
    if b.contains("\\drawing(") || b.contains("\\image(") || b.contains(['\r', '\n']) {
        return None;
    }
    if let Some(r) = part {
        let t = b.get(r.clone())?;
        if t.is_empty()
            || !balanced(t)
            || !text_boundary(b, r.start)
            || !text_boundary(b, r.end)
            || t.contains('$')
        {
            return None;
        }
        let mut out = b.to_owned();
        out.replace_range(r, &apply_tag(s, t, op, width)?);
        Some(out)
    } else {
        apply_tag(s, b, op, width)
    }
}
pub fn fit(content: &Content, mut r: BoxPt, sheet: BoxPt, fixed: bool) -> Option<BoxPt> {
    let (w, h) = content.lines();
    let max = sheet.w - r.x;
    if max < 12 {
        return None;
    }
    let width = (w.ceil() as i32 + 6).clamp(12, max);
    r.w = if fixed { r.w } else { width };
    let rows = (w / (r.w - 3).max(1) as f32).ceil() as i32;
    r.h = h.max(21) + (rows - 1).max(0) * (content.face().pt.max(19) + 7);
    sheet.encloses(r).then_some(r)
}

pub fn insert(
    s: &str,
    at: usize,
    r: BoxPt,
    sheet: BoxPt,
    fixed: bool,
    value: &str,
) -> Option<Patch> {
    if value.trim().is_empty()
        || value.contains(['\\', '[', ']', '{', '}', '$'])
        || value.contains("//")
    {
        return None;
    }
    let b = format!(
        "\\size(17)[\\textcolor(35,47,58)[{}]]",
        value.replace('\n', "\\newline()")
    );
    let r = fit(&Content::parse(s, &b), r, sheet, fixed)?;
    if s.contains("write_presentation") && !fuzukue_v3::layout::uses_frames(s) {
        let sp = crate::indent::panel(s, at, nl(s));
        let dim = if fixed {
            format!(", width={}", r.w)
        } else {
            String::new()
        };
        return Some((
            at..at,
            format!(
                "{}\\place(x={}, y={}{dim}, size=17){{{}}}{}",
                sp.before,
                r.x,
                r.y,
                value.replace('\n', "\\newline()"),
                sp.after
            ),
        ));
    }
    let tag = Meta {
        sizing: if fixed { 2 } else { 1 },
        ..Default::default()
    }
    .write(nl(s));
    let name = if fuzukue_v3::layout::uses_frames(s) {
        "overlay"
    } else {
        "place"
    };
    let sp = crate::indent::panel(s, at, nl(s));
    let body = format!(
        "{}{}{}\\{name}(x={}, y={}, width={}, height={}, wrap=false){{{b}}}{}",
        sp.before, tag, sp.indent, r.x, r.y, r.w, r.h, sp.after
    );
    let mut edits = vec![(at..at, body)];
    edits.extend(import(s, "print"));
    combine(s, edits)
}
pub fn table_rows(s: &str, all: &[Object], i: usize) -> Vec<usize> {
    let obj = &all[i];
    let n = Content::parse(s, obj.content(s)).cells.len();
    if n < 2 {
        return vec![];
    }
    let mut from = i;
    let mut to = i;
    let adjacent = |j: usize| {
        let (a, b) = (&all[j], &all[j + 1]);
        let gap = b.rect.y - a.rect.y - a.rect.h;
        a.rect.x == b.rect.x
            && a.rect.w == b.rect.w
            && (-2..=16).contains(&gap)
            && [a, b]
                .iter()
                .all(|o| Content::parse(s, o.content(s)).cells.len() == n)
    };
    while from > 0 && adjacent(from - 1) {
        from -= 1
    }
    while to + 1 < all.len() && adjacent(to) {
        to += 1
    }
    (from..=to).collect()
}
pub fn resize_column(s: &str, all: &[Object], i: usize, k: usize, delta: i32) -> Option<Patch> {
    let mut edits = vec![];
    for j in table_rows(s, all, i) {
        let o = &all[j];
        if o.locked() {
            return None;
        }
        let b = o.content(s);
        let c = Content::parse(s, b);
        let start = k.min(c.cells.len() - 2);
        let diff = if k == start { delta } else { -delta };
        for (index, d) in [(start, diff), (start + 1, -diff)] {
            let cell = &c.cells[index];
            let width = cell.width.checked_add(d)?;
            if !(16..=2500).contains(&width) {
                return None;
            }
            let range = o.body.start + cell.span.start..o.body.start + cell.body.start;
            edits.push((
                range,
                format!("\\inline_box(width={width}.0,align=\"{}\")[", cell.align),
            ));
        }
    }
    combine(s, edits)
}

pub fn layout(s: &str, slide: &Slide, id: usize, (w, h): (f32, f32)) -> Option<Patch> {
    let names = [
        tr!("deck-title"),
        tr!("deck-title-body"),
        tr!("deck-compare"),
        tr!("deck-mechanism"),
        tr!("deck-deg"),
        tr!("deck-discussion"),
        tr!("deck-article"),
        "",
    ];
    let prev = &s[slide.title.clone()];
    let face = Content::parse(s, prev).face();
    let pt = if prev.contains("\\size(") {
        face.pt
    } else {
        30
    };
    let color = components(face.ink.unwrap_or(0x173755));
    let name = names.get(id)?;
    let title = if id == 7 {
        String::new()
    } else {
        format!("\\size({pt})[\\textcolor({color})[{name}]]")
    };
    let frames = fuzukue_v3::layout::uses_frames(s);
    let (sl, box_name) = if frames {
        ("frame", "overlay")
    } else {
        ("slide", "place")
    };
    let n = nl(s);
    let mut body = String::new();
    let (head, margin) = crate::indent::slide(s, slide.range.end).unwrap_or(("", ""));
    let mut panel = |x: i32, y: i32, width: i32, style: usize, t: &str| -> Option<()> {
        let v = change(s, t, None, Change::Role(style), width)?;
        let (x, y, width) = (
            (x as f32 * w / 720.) as i32,
            (y as f32 * h / 405.) as i32,
            (width as f32 * w / 720.) as i32,
        );
        let height = roles()[style].1 + 10;
        body+=&format!("{n}{margin}\\{box_name}(x={x}, y={y}, width={width}, height={height}, wrap=false){{{v}}}{n}");
        Some(())
    };
    match id {
        0 => {
            panel(32, 150, 650, 1, tr!("deck-talk-title"))?;
            panel(32, 235, 650, 5, tr!("deck-speaker"))?;
        }
        1 => {
            panel(32, 101, 650, 3, tr!("deck-heading"))?;
            panel(32, 165, 650, 5, tr!("deck-body"))?;
        }
        2 => {
            for (x, t) in [
                (32, tr!("deck-condition-a")),
                (380, tr!("deck-condition-b")),
            ] {
                panel(x, 98, 300, 3, t)?;
                panel(x, 158, 300, 5, tr!("deck-result"))?;
            }
        }
        3 | 6 => {
            panel(32, 110, 225, 3, tr!("deck-insert-image"))?;
            panel(286, 106, 395, 2, tr!("deck-point"))?;
            panel(286, 170, 395, 5, tr!("deck-description"))?;
            panel(32, 305, 650, 3, tr!("deck-interpretation"))?;
            panel(32, 362, 650, 8, tr!("deck-source"))?;
        }
        4 => {
            panel(32, 84, 650, 5, tr!("deck-controls"))?;
            for (i, labels) in [
                [
                    tr!("deck-gene"),
                    tr!("deck-prediction"),
                    "$ \"log\"_2 \"FC\" $",
                    "padj",
                ],
                [tr!("deck-item-a"), "—", "—", "—"],
                [tr!("deck-item-b"), "—", "—", "—"],
            ]
            .iter()
            .enumerate()
            {
                let b = labels
                    .iter()
                    .map(|l| format!("\\inline_box(width=162.0)[{l}]"))
                    .collect::<String>();
                panel(32, 143 + 35 * i as i32, 656, if i == 0 { 4 } else { 6 }, &b)?;
            }
            panel(32, 330, 650, 7, tr!("deck-blank-dash"))?;
        }
        5 => {
            panel(32, 90, 652, 1, tr!("deck-conclusion"))?;
            for (x, t) in [
                (32, tr!("deck-observation")),
                (350, tr!("deck-interpretation")),
            ] {
                panel(x, 164, 304, 3, t)?;
                panel(x, 222, 304, 5, tr!("deck-description"))?;
            }
            panel(32, 362, 650, 8, tr!("deck-source"))?;
        }
        _ => {
            let mut num = 1;
            while s.contains(&format!("fz-blank-{num}\"")) {
                num += 1
            }
            body = format!("{n}{margin}\\anchor(\"fz-blank-{num}\"){n}");
        }
    }
    let value = if margin.is_empty() {
        format!("{n}{n}{head}\\{sl}[{title}]{{{body}{n}}}")
    } else {
        format!("{n}{n}{head}\\{sl}[{title}]:{body}{n}{margin} ")
    };
    let mut edits = vec![(slide.range.end..slide.range.end, value)];
    edits.extend(import(s, "print"));
    combine(s, edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_roundtrip() {
        for c in COLORS.iter().map(|v| v.1).chain([UP, DOWN]) {
            assert_eq!(color(&components(c)), Some(c));
            assert_eq!(color(&format!("#{c:06X}")), Some(c));
        }
        for bad in ["#ABC", "0,0,256", "0,0,0,1", "-1,0,0"] {
            assert!(color(bad).is_none())
        }
    }
    #[test]
    fn selection_cannot_rewrite_link_target_or_command() {
        let b = r#"\size(18)[\link("https://example.org")[見出しABC]]"#;
        for word in ["18", "org", "link", "size"] {
            let i = b.find(word).unwrap();
            assert!(change("", b, Some(i..i + word.len()), Change::Point(20), 100).is_none());
        }
        let i = b.find("ABC").unwrap();
        let t = change("", b, Some(i..i + 3), Change::Point(20), 100).unwrap();
        let c = Content::parse("", &t);
        assert_eq!(c.plain(), "見出しABC");
        assert_eq!(c.runs[0].face.pt, 18);
        assert_eq!(c.runs[1].face.pt, 20);
        assert_eq!(
            c.runs[1].face.link.as_ref().unwrap().1,
            "https://example.org"
        );
    }
    #[test]
    fn named_role_replaces_old_size_and_ink() {
        let b = r"\size(12)[\textcolor(0,0,0)[見出し]]";
        let t = change("", b, None, Change::Role(1), 100).unwrap();
        let c = Content::parse("", &t);
        assert_eq!(c.plain(), "見出し");
        assert_eq!(c.face().pt, 26);
        assert_eq!(c.face().ink, Some(COLORS[4].1));
        assert!(c.face().bold);
    }
    #[test]
    fn click_and_drag_sizes_differ_and_empty_drafts_are_ignored() {
        let sheet = BoxPt {
            x: 0,
            y: 0,
            w: 720,
            h: 405,
        };
        let r = BoxPt {
            x: 30,
            y: 40,
            w: 60,
            h: 36,
        };
        let c = Content::parse("", r"\size(17)[文字枠の自動調整]");
        let loose = fit(&c, r, sheet, false).unwrap();
        let fixed = fit(&c, r, sheet, true).unwrap();
        assert_eq!(fixed.w, 60);
        assert!(loose.w > fixed.w);
        assert!(fixed.h > loose.h);
        assert!(insert("", 0, r, sheet, false, "  ").is_none());
    }
}
