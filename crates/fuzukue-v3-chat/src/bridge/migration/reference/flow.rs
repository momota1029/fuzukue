//! Line breaks follow matched text. Unmatched objects keep their native
//! advances. The canvas independently validates every cluster before use.
use super::*;
use std::fmt::Write;
mod vertical;
type Anchor = (usize, Point);
struct Line<'a> {
    p: &'a Paragraph,
    a: usize,
    b: usize,
    page: usize,
    x: i64,
    y: i64,
    widths: Vec<i64>,
    fixed: bool,
    cells: Vec<(Line<'a>, i64)>,
    layer: Option<[i64; 4]>,
}
impl<'a> Line<'a> {
    fn native(p: &'a Paragraph, r: &Row) -> Self {
        Self {
            p,
            a: r.a,
            b: r.b,
            page: r.page,
            x: r.x,
            y: r.y,
            widths: p.widths[r.a..r.b].to_vec(),
            fixed: false,
            cells: vec![],
            layer: None,
        }
    }
    fn write(&self, out: &mut String) -> Option<()> {
        if self.a >= self.b || self.x < 0 || self.y < 0 {
            return None;
        }
        if !out.ends_with('|') {
            out.push(',')
        }
        write!(out, "{}", self.p.rows[0].p).ok()?;
        if let Some(layer) = self.layer {
            for n in layer {
                write!(out, "~{n}").ok()?
            }
        }
        write!(out, ".{}.{}.{}.{}", self.a, self.b, self.y, self.x).ok()?;
        for run in self.widths.chunk_by(|a, b| a == b) {
            write!(out, ".{}", run[0]).ok()?;
            if run.len() > 1 {
                write!(out, "~{}", run.len()).ok()?
            }
        }
        Some(())
    }
}

fn minimum(g: &Glyph, normal: i64) -> i64 {
    match (g.0.as_str(), g.1.as_str()) {
        (" ", _) => normal.min(g.4 / 10),
        (_, "glue") => 0,
        ("，" | "、" | "）" | "』" | "」" | "】" | "．" | "。" | "　", "text") => {
            normal.min(g.4 / 2)
        }
        (_, "text") => normal.min((g.3 * 965 + 500) / 1000),
        _ => g.3,
    }
}

fn widths(p: &Paragraph, a: usize, b: usize, mut x: i64, points: &[Anchor]) -> Vec<i64> {
    let mut w = p.widths[a..b].to_vec();
    let mut last = 0;
    for &(j, q) in points {
        let end = j - a;
        if end <= last {
            continue;
        }
        let seg = &mut w[last..end];
        let mut diff = q.x - p.chars[j].7 - x - seg.iter().sum::<i64>();
        if diff > 0 {
            let mut gaps = (0..seg.len())
                .filter(|&i| p.chars[a + last + i].0 == " ")
                .collect::<Vec<_>>();
            if gaps.is_empty() {
                gaps.push(seg.len() - 1);
            }
            let n = gaps.len() as i64;
            diff = diff.min(20000.max(2500 * n));
            for (k, i) in gaps.into_iter().enumerate() {
                seg[i] += (diff + k as i64) / n
            }
        } else if diff < 0 {
            for elastic in [true, false] {
                for (i, advance) in seg.iter_mut().enumerate().rev() {
                    let g = &p.chars[a + last + i];
                    if elastic != (matches!(g.0.as_str(), " " | "　") || g.1 == "glue") {
                        continue;
                    }
                    let cut = (-diff).min((*advance - minimum(g, *advance)).max(0));
                    *advance -= cut;
                    diff += cut;
                    if diff == 0 {
                        break;
                    }
                }
            }
        }
        x += seg.iter().sum::<i64>();
        last = end;
    }
    w
}

// A relation or binary operator that used to end a line can carry
// stretched glue from that line. At a different reference break only
// reclaim spacing beyond the last measured letter, never formula ink.
fn reclaim_math_glue(chars: &[Glyph], advances: &mut [i64], excess: i64) {
    if excess <= 0 {
        return;
    }
    let spare = |g: &Glyph, w: i64| {
        if g.1 == "math" {
            (w - g.3.max(0)).max(0)
        } else {
            0
        }
    };
    let mut room = chars
        .iter()
        .zip(advances.iter())
        .map(|(g, &w)| spare(g, w))
        .sum::<i64>();
    let mut remaining = excess.min(room);
    for (g, w) in chars.iter().zip(advances) {
        if remaining == 0 {
            break;
        }
        let available = spare(g, *w);
        let delta = (i128::from(available) * i128::from(remaining) / i128::from(room)) as i64;
        *w -= delta;
        remaining -= delta;
        room -= available;
    }
}

fn measured(p: &Paragraph, a: usize, b: usize, x: i64, pts: &[Anchor], right: i64) -> Vec<i64> {
    let mut w = widths(p, a, b, x, pts);
    if let Some(&(last, _)) = pts.last() {
        let excess = x + w.iter().sum::<i64>() - right;
        reclaim_math_glue(&p.chars[last + 1..b], &mut w[last + 1 - a..], excess);
    }
    w
}

fn trim(p: &Paragraph, mut a: usize, mut b: usize) -> (usize, usize) {
    while a < b && p.chars[a].0 == " " {
        a += 1
    }
    while a < b && p.chars[b - 1].0 == " " {
        b -= 1
    }
    (a, b)
}

fn clusters(p: &Paragraph) -> Vec<Vec<Anchor>> {
    let mut groups: Vec<Vec<Anchor>> = vec![];
    for (&k, &pt) in &p.anchors {
        if let Some(line) = groups.last_mut() {
            let prev = line.last().unwrap().1;
            if prev.page == pt.page {
                if pt.y < prev.y - 550 {
                    continue;
                }
                if (pt.y - prev.y).abs() < 550 {
                    if pt.x > prev.x + 300 {
                        line.push((k, pt))
                    }
                    continue;
                }
            }
        }
        groups.push(vec![(k, pt)]);
    }
    if groups.len() > p.rows.len() && groups[0].len() == 1 {
        let (a, first) = groups[0][0];
        let (b, next) = groups[1][0];
        let left = p.rows[0].x;
        if a == 0
            && b == 1
            && first.page == next.page
            && first.x > left + 3 * first.size
            && next.y - first.y > 3 * first.size
            && (next.x - p.chars[b].7 - p.widths[0] - left).abs() <= first.size
        {
            groups.remove(0);
        }
    }
    groups
}
fn split(p: &Paragraph, a: usize, next: Anchor) -> usize {
    let (b, pt) = next;
    if a + 1 == b {
        return b;
    }
    let left = p.rows.iter().map(|r| r.x).min().unwrap();
    let mut pen = pt.x - p.chars[b].7 - p.widths[a + 1..b].iter().sum::<i64>();
    let word = |j: usize| {
        p.chars[j]
            .0
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
    };
    (a + 1..=b)
        .min_by_key(|&i| {
            let mut cost = (pen - left).abs();
            if p.at(i).a == i {
                cost -= 1200
            }
            if p.chars[i].0 == " " {
                cost += 5000
            }
            if word(i - 1) && word(i) {
                cost += 40000
            }
            pen += p.widths[i];
            cost
        })
        .unwrap()
}
fn lines<'a>(p: &'a Paragraph, pdf: &Reference, d: &Layout, movable: bool) -> Vec<Line<'a>> {
    let slides = !d.steps.is_empty();
    let (left, right) = if slides {
        (0, d.width)
    } else {
        (d.left, d.left + d.measure)
    };
    let groups = clusters(p);
    let n = p.rows.len();
    if groups.is_empty()
        || matches!(p.role(), "Display" | "Rule" | "Picture")
        || groups.len() + 2usize.max(n / 3) < n && groups[0][0].0 < p.rows[0].b
    {
        return p
            .rows
            .iter()
            .map(|r| {
                let mut line = Line::native(p, r);
                let y = if r.role == "Rule" {
                    pdf.pages
                        .get(r.page)
                        .and_then(|pg| {
                            pg.rules.iter().find(|[_, y, w, t]| {
                                (w - d.measure).abs() < d.em
                                    && *y > d.top
                                    && *y < d.top + 6 * d.em
                                    && t * 5 < d.em
                            })
                        })
                        .map(|[_, y, _, t]| y + t)
                } else {
                    r.label
                        .as_ref()
                        .and_then(|l| pdf.tags.get(&(r.page, l.clone())).copied())
                };
                if let Some(y) = y.filter(|y| (y - r.y).abs() < 110000) {
                    line.y = y;
                    line.fixed = true
                }
                line
            })
            .collect();
    }
    let mut prefix = 0;
    let (i, q) = groups[0][0];
    while prefix + 1 < n && p.rows[prefix + 1].a <= i {
        if q.x - p.chars[i].7 - p.widths[p.rows[prefix].a..i].iter().sum::<i64>() >= left - 2 * d.em
        {
            break;
        }
        prefix += 1;
    }
    let mut bounds = vec![p.rows[prefix].a];
    for rows in groups.windows(2) {
        bounds.push(split(p, rows[0].last().unwrap().0, rows[1][0]))
    }
    bounds.push(p.chars.len());
    // Native advances include justification from the old breaks.
    // Before dropping an entire paragraph, check the fitted line with
    // its discarded end spaces removed and its new anchors in place.
    let max_width = right - left;
    let overflow = bounds.windows(2).zip(&groups).any(|(span, pts)| {
        let (a, b) = trim(p, span[0], span[1]);
        if p.widths[a..b].iter().sum::<i64>() <= max_width {
            return false;
        }
        let (j, q) = pts[0];
        let x = (q.x - p.chars[j].7 - p.widths[a..j].iter().sum::<i64>()).max(left);
        x + measured(p, a, b, x, pts, right).iter().sum::<i64>() > right + d.em / 4
    });
    let original_pages = p
        .rows
        .iter()
        .map(|r| r.page)
        .collect::<std::collections::BTreeSet<_>>();
    let keep =
        overflow || !movable && original_pages != groups.iter().map(|g| g[0].1.page).collect();
    let mut spans = Vec::new();
    if keep {
        for r in &p.rows {
            let pts = groups
                .iter()
                .filter(|g| movable || g[0].1.page == r.page)
                .map(|g| {
                    let start = g.partition_point(|a| a.0 < r.a);
                    &g[start..g.partition_point(|a| a.0 < r.b)]
                })
                .max_by_key(|v| v.len())
                .unwrap_or_default();
            spans.push((r.a, r.b, pts))
        }
    } else {
        for r in &p.rows[..prefix] {
            spans.push((r.a, r.b, &[][..]))
        }
        spans.extend(
            bounds
                .windows(2)
                .zip(&groups)
                .map(|(w, g)| (w[0], w[1], g.as_slice())),
        );
    }
    let mut result = Vec::new();
    for (k, (a, b, pts)) in spans.into_iter().enumerate() {
        let r = &p.rows[k.min(n - 1)];
        let Some(&(j, q)) = pts.first() else {
            result.push(Line::native(p, r));
            continue;
        };
        let (a, b) = trim(p, a, b);
        if a == b {
            continue;
        }
        let mut x = q.x - p.chars[j].7 - p.widths[a..j].iter().sum::<i64>();
        if x < left - d.em / 4 {
            x = r.x
        }
        x = x.max(0);
        let mut w = measured(p, a, b, x, pts, right);
        if x + w.iter().sum::<i64>() > right + d.em / 4 {
            w = p.widths[a..b].to_vec();
            x = x.min((right - w.iter().sum::<i64>()).max(left));
        }
        x = x.min(d.width - w.iter().sum::<i64>()).max(0);
        result.push(Line {
            p,
            a,
            b,
            page: q.page,
            x,
            y: q.y,
            widths: w,
            fixed: true,
            cells: vec![],
            layer: None,
        });
    }
    result
}

type CellWidths = BTreeMap<(usize, usize, usize), Vec<i64>>;

// A repeated heading reuses the same shaped run. PDF coordinates can
// round differently on each page, but the guide needs identical advances.
fn reuse_widths(cache: &mut CellWidths, key: (usize, usize, usize), widths: &mut Vec<i64>) {
    if let Some(first) = cache.get(&key) {
        widths.clone_from(first);
    } else {
        cache.insert(key, widths.clone());
    }
}

fn table<'a>(
    page: &mut Vec<Line<'a>>,
    widths_by_cell: &mut CellWidths,
    p: &'a Paragraph,
    r: &Row,
    pdf: &Reference,
    d: &Layout,
    movable: bool,
) {
    let t = r.table.as_ref().unwrap();
    let mut item = Line::native(p, r);
    let mut pts = Vec::new();
    for (&i, &q) in p.anchors.range(r.a..r.b) {
        if (!movable && (q.y - r.y).abs() >= 90000) || (q.x - p.chars[i].2).abs() >= 2 * d.em {
            continue;
        }
        if pts.is_empty() {
            item.y = q.y;
            item.fixed = true;
            let x = q.x - p.chars[i].7;
            if i == r.a && (x - r.x).abs() < 1000 {
                item.x = x;
            }
        }
        if (q.y - item.y).abs() < 500 {
            pts.push((i, q))
        }
    }
    let w = widths(p, r.a, r.b, item.x, &pts);
    if item.x + w.iter().sum::<i64>() <= r.end + d.em / 2 {
        item.widths = w
    }
    reuse_widths(widths_by_cell, (r.p, r.a, r.b), &mut item.widths);
    // A side-by-side row can contain text, rules, math and a picture.
    // Only the layout's continuation marker determines the grouping.
    if let Some(leader) = page
        .last_mut()
        .filter(|l| !t.start && l.p.at(l.a).table.is_some())
    {
        if !leader.fixed && item.fixed {
            leader.y = item.y - t.offset;
            leader.fixed = true
        }
        leader.cells.push((item, t.offset));
        return;
    }
    let mut nearest = None;
    for &[top, weight] in &t.rules {
        if weight <= 0 {
            continue;
        }
        for &[_, y, w, h] in pdf.pages.get(r.page).into_iter().flat_map(|pg| &pg.rules) {
            let gap = (y - top - item.y).abs();
            if w * 10 > d.measure * 3
                && (h - weight).abs() < 25
                && gap < d.em
                && nearest.is_none_or(|(delta, _)| gap < delta)
            {
                nearest = Some((gap, y - top));
            }
        }
    }
    if let Some((_, y)) = nearest {
        item.y = y;
        item.fixed = true
    }
    if let Some(prev) = page
        .last()
        .filter(|l| l.p.role() == "Cell" && p.role() == "Cell" && !item.fixed && l.fixed)
    {
        item.y += prev.y - prev.p.at(prev.a).y;
    }
    page.push(item);
}

fn panel<'a>(ps: &[ParagraphRef<'a>], pdf: &Reference, d: &Layout) -> Vec<Line<'a>> {
    let native = || {
        ps.iter()
            .flat_map(|&p| p.rows.iter().map(move |r| Line::native(p, r)))
            .collect()
    };
    if !ps.iter().any(|p| !p.anchors.is_empty()) {
        return native();
    }
    let original = &ps[0].rows[0];
    let Some(slide) = original.slide.as_ref() else {
        return native();
    };
    let mut out: Vec<_> = ps.iter().flat_map(|&p| lines(p, pdf, d, false)).collect();
    if out.is_empty() {
        return native();
    }
    let mut fitted = None;
    let (mut top, mut bottom) = (0, d.height);
    if let Some([x, y, w, h]) = slide.layer {
        let color = if matches!(slide.zone.as_str(), "Left" | "Right" | "Panel") {
            [35, 56, 77]
        } else {
            [14, 27, 42]
        };
        let predicted = y + out[0].y - original.y;
        fitted = pdf.pages[original.page]
            .panels
            .iter()
            .filter(|(c, [a, b, u, v])| {
                *c == color
                    && (a - x).abs() < 2000
                    && (b - predicted).abs() < 12000
                    && (u - w).abs() < 2500
                    && (v - h).abs() < 50000
            })
            .min_by_key(|(_, r)| (r[1] - predicted).abs())
            .map(|(_, bounds)| *bounds);
        let [_, pos, _, height] = fitted.unwrap_or([x, y, w, h]);
        top = pos;
        bottom = pos + height;
        if top < 0 || bottom > d.height {
            return native();
        }
    }
    if out.len() > 1 {
        let mut sizes: Vec<_> = ps
            .iter()
            .flat_map(|p| p.chars.iter())
            .filter(|g| g.1 == "text")
            .map(|g| g.4)
            .collect();
        sizes.sort_unstable();
        let em = sizes.get(sizes.len() / 2).copied().unwrap_or(d.em);
        if slide.zone != "Fixed" {
            vertical::interpolate(&mut out, pdf, top, bottom, em)
        }
        if !vertical::separate(&mut out, top, bottom, em) {
            return native();
        }
    }
    if out
        .iter()
        .any(|r| r.y < top || r.y > bottom || r.x + r.widths.iter().sum::<i64>() > d.width + 500)
        || out.windows(2).any(|v| v[0].y >= v[1].y)
    {
        return native();
    }
    out[0].layer = fitted;
    out
}
type ParagraphRef<'a> = &'a Paragraph;

pub(super) fn plan(
    ps: &[Paragraph],
    pdf: &Reference,
    d: &Layout,
    limits: &[i64],
    movable: bool,
) -> Option<(String, usize, usize)> {
    let n = pdf.pages.len();
    let mut pages = (0..n).map(|_| vec![]).collect::<Vec<_>>();
    if !d.steps.is_empty() {
        let groups = ps.iter().collect::<Vec<_>>();
        for group in groups.chunk_by(|a, b| {
            let same = a.rows[0].page == b.rows[0].page;
            let panel = |p: &Paragraph| p.rows[0].slide.as_ref().and_then(|s| s.panel);
            same && panel(a) == panel(b)
        }) {
            let page = group[0].rows[0].page;
            pages.get_mut(page)?.extend(panel(group, pdf, d));
        }
    } else {
        let mut flow = vec![];
        let mut cell_widths = BTreeMap::new();
        for p in ps {
            if p.rows.iter().all(|r| r.table.is_some()) {
                for r in &p.rows {
                    table(&mut flow, &mut cell_widths, p, r, pdf, d, movable);
                }
            } else {
                flow.extend(lines(p, pdf, d, movable))
            }
        }
        if movable {
            let mut last = 0;
            for row in &mut flow {
                if row.page < last {
                    row.fixed = false
                }
                if row.fixed {
                    last = row.page
                }
            }
            let mut following = n.checked_sub(1)?;
            for row in flow.iter_mut().rev() {
                if row.fixed {
                    following = row.page
                }
                row.page = row.page.min(following);
            }
        }
        let mut last = 0;
        for row in &mut flow {
            if !movable && row.page < last {
                return None;
            }
            row.page = row.page.max(last);
            limits.get(row.page)?;
            last = row.page;
        }
        if movable {
            vertical::paginate(&mut flow, d, limits)?;
        }
        for row in flow {
            pages.get_mut(row.page)?.push(row);
        }
        for (i, rows) in pages.iter_mut().enumerate() {
            vertical::interpolate(rows, pdf, d.top, d.top + d.depth, d.em);
            if !vertical::separate(rows, d.top, limits[i], d.em) {
                if movable {
                    return None;
                }
                *rows = ps
                    .iter()
                    .flat_map(|p| {
                        p.rows
                            .iter()
                            .filter(|r| r.page == i)
                            .map(move |r| Line::native(p, r))
                    })
                    .collect();
            }
        }
    }
    let mut out = d.key.clone();
    let (mut fixed, mut count) = (0, 0);
    for page in pages {
        out.push('|');
        for row in page {
            row.write(&mut out)?;
            fixed += usize::from(row.fixed);
            count += 1;
            for (mut cell, offset) in row.cells {
                cell.y = row.y + offset;
                cell.write(&mut out)?;
                count += 1;
            }
        }
    }
    Some((out, fixed, count))
}

#[test]
fn repeated_header_preserves_advances_only_for_the_same_text_range() {
    let mut cache = CellWidths::new();
    let mut advances = vec![5000, 8000];
    reuse_widths(&mut cache, (4, 0, 2), &mut advances);
    for key in [(4, 2, 4), (5, 0, 2), (4, 0, 2)] {
        let mut next = vec![5001, 7999];
        reuse_widths(&mut cache, key, &mut next);
        assert_eq!(next == advances, key == (4, 0, 2));
    }
}

#[test]
fn fitting_an_inline_tail_reclaims_only_stretched_math_advances() {
    let glyph = |kind: &str, width| {
        Glyph(
            String::new(),
            kind.into(),
            0,
            width,
            10000,
            0,
            0,
            0,
            serde::de::IgnoredAny,
        )
    };
    let glyphs = [
        glyph("text", 5000),
        glyph("math", 17000),
        glyph("math", 8000),
        glyph("math", 99000),
    ];
    let mut widths = [6100, 27000, 13000, 99000];
    reclaim_math_glue(&glyphs, &mut widths, 9000);
    assert_eq!(widths, [6100, 21000, 10000, 99000]);
    reclaim_math_glue(&glyphs, &mut widths, i64::MAX);
    assert_eq!(widths, [6100, 17000, 8000, 99000]);
    reclaim_math_glue(&glyphs, &mut widths, 1);
    assert_eq!(widths, [6100, 17000, 8000, 99000]);
}
