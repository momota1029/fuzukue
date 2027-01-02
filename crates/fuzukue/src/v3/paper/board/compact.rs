//! Transactions target named arguments and cell ranges, not the generated drawing.
use super::*;
use figures::{Pt, Table, Wire};
pub type Region = [usize; 4];
impl Object {
    pub fn from_figure(s: &str, f: Figure) -> Self {
        let [x, y, w, h] = f.rect;
        let mut full = f.call.clone();
        let mut meta = Meta::default();
        if let Some(prev) = s[..full.start]
            .trim_end_matches([' ', '\t'])
            .strip_suffix('\n')
        {
            let from = prev.rfind('\n').map_or(0, |n| n + 1);
            if let Some(m) = Meta::read(&prev[from..]) {
                full.start = from;
                meta = m;
            }
        }
        Self {
            call: f.call.clone(),
            body: f.body.clone(),
            rect: BoxPt { x, y, w, h },
            fig: Some(f),
            ink: None,
            fields: std::array::from_fn(|_| 0..0),
            full,
            meta,
        }
    }
    pub fn name(&self) -> Option<&str> {
        self.fig.as_ref()?.id.as_deref()
    }
    pub fn grid(&self) -> Option<&Table> {
        self.fig.as_ref()?.table.as_ref()
    }
    pub fn wire(&self) -> Option<&Wire> {
        self.fig.as_ref()?.wire.as_ref()
    }
    pub fn cell(&self, p: Pt) -> Option<(usize, usize)> {
        Some(self.grid()?.cell(p.0 - self.rect.x, p.1 - self.rect.y))
    }
    pub fn area(&self, [a, b, c, d]: Region) -> Option<BoxPt> {
        let t = self.grid()?;
        if c >= t.rows.len() || d >= t.widths.len() {
            return None;
        }
        let [x, y, ..] = t.bounds(a, b);
        let [r, l, w, h] = t.bounds(c, d);
        Some(BoxPt {
            x: x + self.rect.x,
            y: y + self.rect.y,
            w: r + w - x,
            h: l + h - y,
        })
    }
    pub fn permits_empty(&self) -> bool {
        self.fig.as_ref().is_some_and(|f| {
            f.table.is_some()
                || !f.shape.is_empty()
                || f.paint.fill.is_some()
                || f.paint.stroke.is_some()
        })
    }
    fn args(&self, s: &str) -> Option<Args> {
        if let Some(f) = &self.fig {
            return Some(f.args.clone());
        }
        s[self.call.clone()].starts_with("\\place(").then_some(())?;
        Args::parse(s, self.call.start + 6)
    }
}
pub fn insert(s: &str, at: usize, shape: &str, from: Pt, to: Pt) -> Option<Patch> {
    let n = nl(s);
    let sp = crate::indent::panel(s, at, n);
    let raw = if matches!(shape, "wire" | "line" | "bar" | "both") {
        let style = match shape {
            "line" => ", end=\"none\"",
            "bar" => ", end=\"bar\"",
            "both" => ", start=\"arrow\"",
            _ => "",
        };
        format!(
            "\\wire(pt({},{}), pt({},{}){style})",
            from.0, from.1, to.0, to.1
        )
    } else {
        let r = BoxPt::rect(from, to);
        if r.w < 12 || r.h < 22 {
            return None;
        }
        format!(
            "\\place(x={}, y={}, width={}, height={}, shape=\"{shape}\", fill=\"mint\"){{}}",
            r.x, r.y, r.w, r.h
        )
    };
    Some((at..at, format!("{}{raw}{}", sp.before, sp.after)))
}
fn point((x, y): Pt) -> String {
    format!("pt({x},{y})")
}
fn id(s: &str, i: usize) -> String {
    let mut n = i + 1;
    loop {
        let key = format!("node{n}");
        if !s.contains(&format!("\"{key}\"")) {
            return key;
        }
        n += 10000
    }
}
fn bind(s: &str, o: &Object, i: usize, changes: &mut Vec<Patch>) -> Option<String> {
    if o.wire().is_some() || o.locked() {
        return None;
    }
    let name = if let Some(name) = o.name() {
        name.to_owned()
    } else {
        let name = id(s, i);
        changes.push(o.args(s)?.edit("id", format!("\"{name}\"")));
        name
    };
    Some(format!("\"{name}\""))
}
pub fn snap(all: &[Object], i: usize, p: Pt) -> Option<usize> {
    all.iter().enumerate().rposition(|(j, o)| {
        let r = o.visible();
        i != j
            && !o.locked()
            && o.wire().is_none()
            && p.0 >= r.x - 6
            && p.1 >= r.y - 6
            && p.0 <= r.x + r.w + 6
            && p.1 <= r.y + r.h + 6
    })
}
pub fn endpoint(s: &str, all: &[Object], i: usize, k: usize, p: Pt) -> Option<Patch> {
    let o = &all[i];
    let mut edits = vec![];
    let value = if let Some(j) = snap(all, i, p) {
        bind(s, &all[j], j, &mut edits)?
    } else {
        point(p)
    };
    edits.push(o.args(s)?.edit(&k.to_string(), value));
    combine(s, edits)
}
pub fn action(s: &str, all: &[Object], ids: &[usize], cmd: Command) -> Option<Patch> {
    use Command::*;
    let mut changes = vec![];
    if let (Connect(k), [a, b]) = (cmd, ids) {
        let i = bind(s, &all[*a], *a, &mut changes)?;
        let j = bind(s, &all[*b], *b, &mut changes)?;
        let at = all[*a].call.end.max(all[*b].call.end);
        let style = match k {
            2 => ", end=\"bar\"",
            3 => ", dash=true",
            _ => "",
        };
        changes.push((
            at..at,
            format!("{}{}\\wire({i}, {j}{style})", nl(s), all[*a].indent(s)?),
        ));
        return combine(s, changes);
    }
    for &i in ids {
        let o = &all[i];
        if o.wire().is_none() && matches!(cmd, Detach | Reverse | Wire(_)) {
            let (a, b) = links(all, s, i)?;
            let (u, v) = endpoints(all[a].visible(), all[b].visible());
            let tag = match o.meta.style {
                2 => ", end=\"bar\"",
                3 => ", dash=true",
                _ => "",
            };
            let (u, v) = if matches!(cmd, Reverse) {
                (v, u)
            } else {
                (u, v)
            };
            if !matches!(cmd, Detach | Reverse) {
                return None;
            }
            changes.push((
                o.full.clone(),
                format!("{}\\wire({}, {}{tag})", o.indent(s)?, point(u), point(v)),
            ));
            continue;
        }
        let args = o.args(s)?;
        match cmd {
            Attribute(k, v) => changes.push(args.edit(k, v.to_owned())),
            Detach => {
                for (k, p) in o.wire()?.points.iter().enumerate() {
                    changes.push(args.edit(&k.to_string(), point(*p)))
                }
            }
            Reverse => {
                for (k, j) in [("0", "1"), ("1", "0")] {
                    changes.push(args.edit(k, s[args.items.get(j)?.clone()].to_owned()))
                }
            }
            Wire(k) => {
                let end = match k {
                    2 => "bar",
                    4 => "none",
                    _ => "arrow",
                };
                changes.push(args.edit("end", format!("\"{end}\"")));
                if k == 3 || args.items.contains_key("dash") {
                    changes.push(args.edit("dash", (k == 3).to_string()))
                }
                if k == 5 || args.items.contains_key("start") {
                    changes.push(args.edit(
                        "start",
                        if k == 5 { "\"arrow\"" } else { "\"none\"" }.into(),
                    ))
                }
            }
            _ => return None,
        }
    }
    combine(s, changes)
}
pub fn duplicate(s: &str, all: &[Object], ids: &[usize], sheet: BoxPt) -> Option<Patch> {
    let b = bounds(all, ids)?;
    let offset = |x, w, m| {
        if x + w + 12 <= m {
            12
        } else if x >= 12 {
            -12
        } else {
            0
        }
    };
    let (dx, dy) = (offset(b.x, b.w, sheet.w), offset(b.y, b.h, sheet.h));
    let mut out = String::new();
    let mut at = 0;
    for &i in ids {
        let o = &all[i];
        if o.content(s).contains("\\anchor(") || o.content(s).contains("\\slide_label(") {
            return None;
        }
        let mut edits = vec![];
        let args = o.args(s)?;
        if o.name().is_some() {
            edits.push(args.edit("id", format!("\"{}\"", id(s, i))))
        }
        if let Some(w) = o.wire() {
            for (k, (x, y)) in w.points.into_iter().enumerate() {
                let v = w.names[k]
                    .as_ref()
                    .and_then(|n| ids.iter().find(|&&j| all[j].name() == Some(n.as_str())))
                    .map(|&j| format!("\"{}\"", id(s, j)))
                    .unwrap_or_else(|| point((x + dx, y + dy)));
                edits.push(args.edit(&k.to_string(), v))
            }
        } else {
            edits.push(args.edit("x", (o.rect.x + dx).to_string()));
            edits.push(args.edit("y", (o.rect.y + dy).to_string()))
        }
        let mut raw = s[o.call.clone()].to_string();
        if let Some((r, v)) = combine(s, edits) {
            raw.replace_range(r.start - o.call.start..r.end - o.call.start, &v)
        }
        out += nl(s);
        out += nl(s);
        out += o.indent(s)?;
        out += &raw;
        at = at.max(o.call.end)
    }
    Some((at..at, out))
}
pub fn sizes(v: &[i32]) -> String {
    format!(
        "\"{}\"",
        v.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}
pub fn scope(t: &Table, [a, b, c, d]: Region, kind: usize) -> Region {
    let (m, n) = (t.rows.len() - 1, t.widths.len() - 1);
    match kind {
        1 => [a, 0, c, n],
        2 => [0, b, m, d],
        3 => [0, 0, m, n],
        _ => [a, b, c, d],
    }
}
pub fn resize(t: &Table, idx: usize, d: i32, row: bool) -> Option<Patch> {
    let mut list = if row {
        t.heights.clone()
    } else {
        t.widths.clone()
    };
    if list.len() < 2 {
        return None;
    }
    let i = idx.min(list.len() - 2);
    let d = if idx == i { d } else { -d };
    let min = if row { 21 } else { 16 };
    if list[i] + d < min || list[i + 1] - d < min {
        return None;
    }
    list[i] += d;
    list[i + 1] -= d;
    Some(
        t.args
            .edit(if row { "heights" } else { "widths" }, sizes(&list)),
    )
}
fn indent_at(s: &str, at: usize) -> &str {
    let before = s[..at].rsplit('\n').next().unwrap_or("");
    &before[..before.len() - before.trim_start().len()]
}
fn add_rule(s: &str, t: &Table, value: String) -> Patch {
    let at = t.insert;
    let pad = indent_at(s, at);
    (at..at, format!("{value}{}{pad}", nl(s)))
}
pub fn property(s: &str, o: &Object, sel: Option<Region>, key: &str, v: String) -> Option<Patch> {
    if let Some(t) = o.grid() {
        let r = sel.unwrap_or_else(|| scope(t, [0; 4], 3));
        let [a, b, c, d] = r;
        if c >= t.rows.len() || d >= t.widths.len() {
            return None;
        }
        if let Some(rule) = t
            .rules
            .iter()
            .rev()
            .find(|p| {
                p.scope != "\\merge"
                    && p.rect[0] <= c
                    && p.rect[2] >= a
                    && p.rect[1] <= d
                    && p.rect[3] >= b
                    && (p.rect == r || p.args.items.contains_key(key))
            })
            .filter(|p| p.rect == r)
        {
            return Some(rule.args.edit(key, v));
        }
        let args = if a == c && b == d {
            format!("cell_style({},{}, ", a + 1, b + 1)
        } else if a == c && b == 0 && d + 1 == t.widths.len() {
            format!("row_style({}, ", a + 1)
        } else if b == d && a == 0 && c + 1 == t.rows.len() {
            format!("column_style({}, ", b + 1)
        } else {
            format!("range_style({},{},{},{}, ", a + 1, b + 1, c + 1, d + 1)
        };
        return Some(add_rule(s, t, format!("\\{args}{key}={v})")));
    }
    Some(o.args(s)?.edit(key, v))
}
pub fn table_edit(s: &str, t: &Table, sel: Region, cmd: &str) -> Option<Patch> {
    let [a, b, c, d] = sel;
    if a > c || b > d || c >= t.rows.len() || d >= t.widths.len() {
        return None;
    }
    let n = nl(s);
    if cmd == "split" {
        let rule = t
            .rules
            .iter()
            .find(|r| r.scope == "\\merge" && r.rect[0] == a && r.rect[1] == b)?;
        // First and last rules may share a line with the table braces.
        let start = s[..rule.range.start].rfind('\n').map_or(0, |i| i + 1);
        let end = s[rule.range.end..]
            .find('\n')
            .map_or(s.len(), |i| rule.range.end + i + 1);
        let range = if s[start..rule.range.start].trim().is_empty()
            && s[rule.range.end..end].trim().is_empty()
        {
            start..end
        } else {
            rule.range.clone()
        };
        return Some((range, String::new()));
    }
    if cmd == "merge" {
        if a != c
            || d <= b
            || t.rows[a].cells[b..=d].iter().any(|v| v.span != 1)
            || t.rows[a].cells[b + 1..=d]
                .iter()
                .any(|v| !v.text.is_empty())
        {
            return None;
        }
        return Some(add_rule(
            s,
            t,
            format!("\\merge({},{},{},{})", a + 1, b + 1, a + 1, d + 1),
        ));
    }
    let row = cmd.ends_with("row");
    let remove = cmd.starts_with("del");
    let pos = if row { a } else { b };
    let len = if row { t.rows.len() } else { t.widths.len() };
    if remove && len == 1 || !remove && len >= if row { 128 } else { 32 } {
        return None;
    }
    let mut edits = vec![];
    for rule in &t.rules {
        if rule.scope == "\\column_style" && row || rule.scope == "\\row_style" && !row {
            continue;
        }
        let axis = usize::from(!row);
        let (lo, hi) = (rule.rect[axis], rule.rect[axis + 2]);
        if remove && lo == hi && lo == pos {
            edits.push((rule.range.clone(), String::new()));
            continue;
        }
        if rule.scope == "\\merge" && !row && remove && pos == lo {
            return None;
        }
        let fields = match rule.scope.as_str() {
            "\\cell_style" => vec![(axis, lo)],
            "\\row_style" | "\\column_style" => vec![(0, lo)],
            _ => vec![(axis, lo), (axis + 2, hi)],
        };
        for (k, value) in fields {
            if value > pos || remove && k >= 2 && value == pos {
                let n = if remove { value } else { value + 2 };
                edits.push(rule.args.edit(&k.to_string(), n.to_string()))
            }
        }
    }
    if row {
        let current = &t.rows[a];
        let pad = indent_at(s, current.range.start);
        if remove {
            edits.push((current.range.clone(), String::new()))
        } else {
            edits.push((
                current.range.end..current.range.end,
                format!("{n}{pad}\\row[{}]", vec![""; t.widths.len()].join(" & ")),
            ))
        }
    } else {
        let mut align = t.align.clone();
        if remove {
            align.remove(b);
        } else {
            align.insert(b + 1, align[b].clone())
        }
        edits.push((t.cols.clone(), align.join(",")));
        for row in &t.rows {
            let r = row.cells[b].text.clone();
            if remove {
                let range = if b > 0 {
                    row.cells[b - 1].text.end..r.end
                } else {
                    r.start..row.cells[1].text.start
                };
                edits.push((range, String::new()))
            } else {
                edits.push((r.end..r.end, " & ".into()))
            }
        }
    }
    let key = if row { "heights" } else { "widths" };
    if t.args.items.contains_key(key) {
        let mut list = if row {
            t.heights.clone()
        } else {
            t.widths.clone()
        };
        if remove {
            list.remove(pos);
        } else {
            list.insert(pos + 1, list[pos])
        }
        edits.push(t.args.edit(key, sizes(&list)))
    }
    combine(s, edits)
}
impl Object {
    pub fn shifted_copy(&self, s: &str, r: BoxPt) -> String {
        format!(
            "{}{}{}",
            nl(s),
            self.indent(s).unwrap_or(""),
            self.rewrite(s, r, None, &Meta::default())
        )
    }
}

pub fn background(s: &str, slide: usize) -> Option<(Span, u32)> {
    let mut current = 0;
    let mut at = 0;
    for l in s.split_inclusive('\n') {
        let base = at;
        at += l.len();
        let t = l.trim();
        if t.starts_with("\\slide[") || t.starts_with("\\frame[") {
            current += 1
        }
        if current == slide + 1 {
            if let Some(c) = t.strip_prefix("// background: ") {
                let start = base + l.find(c)?;
                return Some((start..start + c.len(), figures::color(c)?));
            }
        }
    }
    None
}
pub fn set_background(s: &str, slide: &Slide, i: usize, c: u32) -> Option<Patch> {
    if let Some((r, _)) = background(s, i) {
        return Some((r, format!("#{c:06X}")));
    }
    let start = slide.title.end + 1;
    let at = start + s[start..slide.end].find('\n')? + 1;
    Some((at..at, format!("// background: #{c:06X}{}", nl(s))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn objects(s: &str) -> Vec<Object> {
        figures::figures(s)
            .into_iter()
            .map(|f| Object::from_figure(s, f))
            .collect()
    }
    fn apply(s: &str, edit: Option<Patch>) -> String {
        let (r, v) = edit.unwrap();
        let mut out = s.to_owned();
        out.replace_range(r, &v);
        out
    }
    const SHEET: BoxPt = BoxPt {
        x: 0,
        y: 0,
        w: 720,
        h: 405,
    };
    const FLOW:&str="...\r\n\\slide[T]{\r\n  // keep this\r\n  \\place(id=\"a\", x=32, y=72, shape=\"rect\"){A}\r\n  \\place(id=\"b\", x=230, y=72, shape=\"round\"){B}\r\n  \\wire(\"a\", \"b\")\r\n}\r\n";
    const GRID:&str="...\n\\slide[T]{\n\\place(x=30, y=100){\n  \\table(widths=\"80,90,100\")[l,c,r]{\n    \\column_style(2, fill=\"teal\")\n    \\row[A & & C]\n    // keep\n    \\row[D & E & F]\n  }\n}\n}\n";
    #[test]
    fn only_one_coordinate_changes() {
        let all = objects(FLOW);
        let moved = apply(FLOW, plan(FLOW, &all, &[1], SHEET, Command::Move(0, 30)));
        assert_eq!(moved, FLOW.replace("230, y=72", "230, y=102"));
        let b = objects(&moved);
        assert_ne!(b[2].wire().unwrap().points, all[2].wire().unwrap().points);
        let free = apply(FLOW, plan(FLOW, &all, &[2], SHEET, Command::Detach));
        assert!(free.contains("\\wire(pt("));
        let half = apply(FLOW, endpoint(FLOW, &all, 2, 1, (350, 230)));
        assert_eq!(half, FLOW.replace("\"a\", \"b\"", "\"a\", pt(350,230)"));
        assert_eq!(
            FLOW,
            apply(&half, endpoint(&half, &objects(&half), 2, 1, (230, 80)))
        );
    }
    #[test]
    fn preserve_utf8_and_annotations() {
        let src = FLOW.replace("{A}", "{\\jump(\"other\")[要点]}");
        let canonical = fuzukue_v3::layout::normalize(&src);
        let out = fuzukue_v3::math::for_composer(&canonical);
        for token in ["要点", "// keep", "\\slide[T]", "\n}"] {
            let original = canonical.find(token).unwrap();
            let n = out.lowered(original).unwrap();
            assert_eq!(out.original(n), Some(original));
            assert!(out.text[n..].starts_with(token))
        }
        assert!(!out.text.contains("\\wire("));
        assert_eq!(out.text, fuzukue_v3::math::for_composer(&canonical).text)
    }
    #[test]
    fn scope_and_text_are_independent() {
        let mut s = GRID.to_owned();
        for fill in ["white", "mint", "none"] {
            let obj = objects(&s);
            s = apply(
                &s,
                property(
                    &s,
                    &obj[0],
                    Some([0, 1, 0, 1]),
                    "fill",
                    format!("\"{fill}\""),
                ),
            );
        }
        assert_eq!(s.matches("cell_style").count(), 1);
        assert!(s.contains("\\row[A & & C]"));
        let grid = objects(&s)[0].grid().unwrap().clone();
        assert_eq!(grid.rows[0].cells[1].paint.fill, None);
        assert_eq!(grid.rows[1].cells[1].paint.fill, Some(0x006666));
        let after = apply(&s, table_edit(&s, &grid, [0, 0, 0, 0], "addcol"));
        assert!(after.contains("column_style(3,"));
        assert!(after.contains("cell_style(1,3,"));
        assert!(after.contains("// keep"));
        assert_eq!(
            objects(&after)[0].grid().unwrap().widths,
            vec![80, 80, 90, 100]
        );
    }
    #[test]
    fn merge_does_not_discard_data() {
        let t = objects(GRID)[0].grid().unwrap().clone();
        assert!(table_edit(GRID, &t, [0, 0, 0, 2], "merge").is_none());
        let s = apply(GRID, table_edit(GRID, &t, [0, 0, 0, 1], "merge"));
        let t = objects(&s)[0].grid().unwrap().clone();
        assert_eq!(t.cell(120, 10), (0, 0));
        assert_eq!(t.bounds(0, 0)[2], 170);
        assert_eq!(apply(&s, table_edit(&s, &t, [0, 0, 0, 0], "split")), GRID)
    }
    #[test]
    fn editing_an_inline_row_never_duplicates_or_removes_the_table_header() {
        let s = GRID.replace("{\n    \\column_style(2, fill=\"teal\")\n    ", "{");
        let grid = objects(&s)[0].grid().unwrap().clone();
        let added = apply(&s, table_edit(&s, &grid, [0; 4], "addrow"));
        assert_eq!(added.matches("\\table(").count(), 1);
        assert_eq!(objects(&added)[0].grid().unwrap().rows.len(), 3);
        let merged = apply(&s, table_edit(&s, &grid, [0, 0, 0, 1], "merge"));
        let grid = objects(&merged)[0].grid().unwrap().clone();
        let split = apply(&merged, table_edit(&merged, &grid, [0; 4], "split"));
        assert_eq!(objects(&split)[0].grid().unwrap().rows[0].cells[0].span, 1);
        assert!(split.contains("\\row[A & & C]"));
    }
    #[test]
    fn repeated_ids_on_distinct_frames_resolve_locally() {
        let frame = FLOW
            .split_once("...\r\n")
            .unwrap()
            .1
            .replace("\\slide[", "\\frame[");
        let s = format!("...\n~~~~yu\n~~~\n{frame}~~~~\n{frame}{frame}");
        let all = objects(&s);
        assert_eq!(all.len(), 6);
        assert!(all[2].wire().is_some() && all[5].wire().is_some());
    }
    #[test]
    fn expressions_and_code_examples_are_untouched() {
        let s="...\n\\place(x=margin,y=top+gap){X}\n\u{60}\u{60}\u{60}yu\n\\wire(pt(0,0),pt(10,4))\n\u{60}\u{60}\u{60}\n";
        assert!(objects(s).is_empty());
        assert_eq!(fuzukue_v3::math::for_composer(s).text, s)
    }
    #[test]
    fn spreadsheet_import_never_runs_markup() {
        let s = "write_presentation manuscript::get()\n...\n";
        let make = |v| table(s, s.len(), (720., 405.), false, v);
        for value in ["X\tY\nZ", "A & B", "\\wire()", "X\t// note"] {
            assert!(make(value).is_none())
        }
        let t = apply(s, make("X\tY\nZ\t"));
        assert_eq!(t.matches("\\place(").count(), 1);
        assert!(objects(&t)[0].grid().unwrap().rows[1].cells[1]
            .text
            .is_empty())
    }

    #[test]
    fn japanese_article_drawings_follow_the_paragraph() {
        let src = "write_japanese(manuscript::get())\n...\n図\n\n\\place(id=\"a\", x=20, y=40, shape=\"rect\"){始点}\n\\wire(\"a\", pt(170,50))\n\n次の段落\n";
        let doc = fuzukue_v3::math::for_composer(src);
        assert_eq!(doc.text.matches("\\drawing(").count(), 1);
        assert!(!doc.text.contains("\\wire("));
        for token in ["始点", "次の段落"] {
            let at = src.find(token).unwrap();
            let drawn = doc.lowered(at).unwrap();
            assert_eq!(doc.original(drawn), Some(at));
            assert!(doc.text[drawn..].starts_with(token))
        }
        let literal = src.replace("始点", "\\custom[式]");
        assert_eq!(fuzukue_v3::math::for_composer(&literal).text, literal);
    }
}
