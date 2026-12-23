//! Interpolate unmatched rows, then pool only the baselines that would
//! produce overlapping ink. Use horizontal bins so tall adjacent equations
//! do not have to use their full heights where their ink is disjoint.
use super::*;

pub(super) fn interpolate(rows: &mut [Line<'_>], pdf: &Reference, top: i64, bottom: i64, em: i64) {
    let mut fixed = vec![];
    let mut last = None;
    for (i, row) in rows.iter_mut().enumerate() {
        if !row.fixed {
            continue;
        }
        if last.is_some_and(|(k, y): (usize, i64)| y + (i - k) as i64 * 600 > row.y) {
            row.fixed = false;
            row.y = row.p.at(row.a).y;
        } else {
            fixed.push(i);
            last = Some((i, row.y));
        }
    }
    let (mut start, mut prev, mut old_a) = (0, top, top);
    fixed.push(rows.len());
    for end in fixed {
        let next = rows.get(end).map_or(bottom, |r| r.y);
        let old_b = rows.get(end).map_or(bottom, |r| r.p.at(r.a).y);
        let mut last = prev;
        let n = (end + 1 - start) as i64;
        let gap = (em / 2).min(((next - prev) / n).max(1));
        for (j, row) in rows[start..end].iter_mut().enumerate() {
            let low = last + gap;
            let high = next - (n - 1 - j as i64) * gap;
            let ratio = if old_a < old_b && (old_a..=old_b).contains(&row.y) {
                (row.y - old_a) as f64 / (old_b - old_a) as f64
            } else {
                (j + 1) as f64 / n as f64
            };
            let mut y = prev + ((next - prev) as f64 * ratio).round() as i64;
            if row.p.role() == "Display" && low <= high {
                if let Some(&v) = pdf
                    .math
                    .get(row.page)
                    .into_iter()
                    .flatten()
                    .filter(|&&v| (low..=high).contains(&v) && (v - y).abs() < em)
                    .min_by_key(|&&v| (v - y).abs())
                {
                    y = v
                }
            }
            row.y = last.max(high.min(low.max(y)));
            last = row.y;
        }
        start = end + 1;
        prev = next;
        if let Some(r) = rows.get(end) {
            old_a = r.p.at(r.b - 1).y;
        }
    }
}

fn profile(row: &Line<'_>, em: i64) -> BTreeMap<i64, (i64, i64)> {
    let p = row.p;
    if !row.cells.is_empty() || matches!(p.role(), "Cell" | "Node") {
        let r = p.at(row.a);
        let mut up = r.up;
        let mut down = r.down;
        for (child, offset) in &row.cells {
            let cell = child.p.at(child.a);
            up = up.max(cell.up - offset);
            down = down.max(cell.down + offset);
        }
        return BTreeMap::from([(-1, (up, down))]);
    }
    let cell = 1000.max(em / 3);
    let mut out = BTreeMap::new();
    let mut x = row.x;
    for (g, step) in p.chars[row.a..row.b].iter().zip(&row.widths) {
        let left = (x + g.7).max(0);
        let right = (x + g.7 + g.3).max(left + 1);
        x += step;
        if g.1 == "glue" || g.0.trim().is_empty() {
            continue;
        }
        let (mut up, mut down) = (g.5, g.6);
        if up + down == 0 {
            let (a, b) = if g.letter(false).is_some() {
                (88, 12)
            } else {
                (73, 20)
            };
            up = (g.4 * a + 50) / 100;
            down = (g.4 * b + 50) / 100;
        }
        for k in left / cell..=(right - 1) / cell {
            let v = out.entry(k).or_insert((0, 0));
            v.0 = up.max(v.0);
            v.1 = down.max(v.1);
        }
    }
    if out.is_empty() {
        out.insert(-1, (0, 0));
    }
    if p.role() == "Box" {
        let mut up = out.values().map(|v| v.0).max().unwrap();
        let mut down = out.values().map(|v| v.1).max().unwrap();
        if row.a == 0 {
            up += 6974
        }
        if row.b == p.chars.len() {
            down += 6974
        }
        return BTreeMap::from([(-1, (up, down))]);
    }
    out
}

// Track the lowest ink in each horizontal bin. Both pagination and
// baseline placement use this exact clearance test.
type Ink = BTreeMap<i64, (i64, i64)>;
struct Clearance {
    top: i64,
    y: i64,
    floor: i64,
    lows: BTreeMap<i64, i64>,
    previous_cell: Option<bool>,
}
impl Clearance {
    fn new(top: i64) -> Self {
        Self {
            top,
            y: top,
            floor: top,
            lows: BTreeMap::from([(-1, top)]),
            previous_cell: None,
        }
    }

    fn add(&mut self, ink: &Ink, cell: bool, em: i64) -> i64 {
        let pad = match self.previous_cell.replace(cell) {
            None => 0,
            Some(previous) => {
                self.y += em / 3;
                if previous && cell {
                    0
                } else {
                    200.max(em / 24)
                }
            }
        };
        for (&col, &(up, _)) in ink {
            let min = if col < 0 {
                self.floor
            } else {
                self.lows[&-1].max(*self.lows.get(&col).unwrap_or(&self.top))
            };
            self.y = self.y.max(min + up + pad);
        }
        for (&col, &(_, down)) in ink {
            let base = self.lows.entry(col).or_insert(self.top);
            *base = (*base).max(self.y + down);
            self.floor = self.floor.max(*base);
        }
        self.y
    }
}

mod pagination;
pub(super) use pagination::paginate;

pub(super) fn separate(rows: &mut [Line<'_>], top: i64, bottom: i64, em: i64) -> bool {
    let mut offsets = vec![];
    let mut space = Clearance::new(top);
    for row in rows.iter() {
        offsets.push(space.add(&profile(row, em), row.p.role() == "Cell", em));
        if space.floor > bottom {
            return false;
        }
    }
    let slack = bottom - space.floor;
    // Weighted isotonic regression in the space left after ink clearance.
    let mut pools: Vec<(usize, usize, i64, i64)> = Vec::new();
    for (i, (row, offset)) in rows.iter().zip(&offsets).enumerate() {
        let mut weight = if row.fixed { 16 } else { 1 };
        if matches!(row.p.role(), "Unit" | "Rule") {
            weight *= 8
        }
        pools.push((i, i + 1, weight * (row.y - offset), weight));
        while pools.len() > 1 {
            let n = pools.len();
            let (a, _, x, u) = pools[n - 2];
            let (_, b, y, v) = pools[n - 1];
            if i128::from(x) * i128::from(v) <= i128::from(y) * i128::from(u) {
                break;
            }
            pools.pop();
            pools[n - 2] = (a, b, x + y, u + v);
        }
    }
    for (a, b, sum, w) in pools {
        let extra = ((sum as f64 / w as f64).round() as i64).clamp(0, slack);
        for i in a..b {
            let y = offsets[i] + extra;
            rows[i].fixed &= rows[i].y == y;
            rows[i].y = y;
        }
    }
    true
}
