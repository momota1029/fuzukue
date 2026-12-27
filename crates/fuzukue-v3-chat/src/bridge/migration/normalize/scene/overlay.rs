//! A page-sized TikZ background has a fixed coordinate system. Extending
//! an ornament past the trim must not shrink or move the whole picture.
use super::{ink, Color, Point, Scene, Shape};
use std::f64::consts::TAU;
use std::fmt::Write;

impl Scene<'_> {
    pub(super) fn background(&self) -> Option<Color> {
        let sheet = self.nodes.get("current page")?;
        let first = self.items.first()?;
        let Shape::Rect(a, b) = first.shape else {
            return None;
        };
        let corners = a.0.min(b.0).abs()
            + a.1.max(b.1).abs()
            + (a.0.max(b.0) - 2. * sheet.rx).abs()
            + (a.1.min(b.1) + 2. * sheet.ry).abs();
        first
            .fill
            .filter(|_| first.stroke.is_none() && corners < 1e-6)
    }

    pub(super) fn backdrop(&self, width: usize, height: usize) -> Option<String> {
        let bg = ink(self.background()?);
        // The slide text grid rounds in thousandths of an em. Keep a
        // hundredth of a point of clearance at the two far edges.
        let (w, h) = (width * 100 - 1, height * 100 - 1);
        let mut code = format!("\\place(x=0,y=0,width={width},height={height},wrap=false){{\n\n\\fit(10){{\n\n\\drawing({w},{h},{{\n    fill({bg},rect(pt(0,0),pt({w},{h})))\n");
        let scale = 7200. / 2.54;
        for item in &self.items[1..] {
            let Shape::Circle((x, y), r) = item.shape else {
                return None;
            };
            let center = ((x * scale).round(), (-y * scale).round());
            let radius = (r * scale).round();
            let sheet = (w as f64, h as f64);
            if let Some(color) = item.fill {
                for part in circle(sheet, center, radius, None)? {
                    writeln!(code, "    fill({},{part})", ink(color)).ok()?;
                }
            }
            if let Some(color) = item.stroke {
                let dash = if item.dash { "dash=230,gap=140," } else { "" };
                for part in circle(sheet, center, radius, Some(item.pen))? {
                    writeln!(
                        code,
                        "    paint(pen(width={},{dash}{}),{part})",
                        item.pen,
                        ink(color)
                    )
                    .ok()?;
                }
            }
        }
        code.push_str("})\n\n}\n\n}");
        (code.len() < 32768).then_some(code)
    }
}

// Find the visible angular intervals analytically. Only the ink of a
// stroke needs an inset. A filled arc closes along the edges of the page,
// including a corner if the disk covers it.
fn circle((w, h): Point, (x, y): Point, r: f64, stroke: Option<usize>) -> Option<Vec<String>> {
    if r < 1. {
        return None;
    }
    let pad = stroke.unwrap_or(0) as f64 / 2. + 1.;
    let (right, bottom) = (w - pad, h - pad);
    let inside = |a: f64, b: f64| (pad..=right).contains(&a) && (pad..=bottom).contains(&b);
    if inside(x - r, y - r) && inside(x + r, y + r) {
        return Some(vec![format!("circle(pt({x},{y}),{r})")]);
    }
    let mut cuts = Vec::new();
    for a in [pad, right] {
        let cos = (a - x) / r;
        if cos.abs() < 1. {
            let u = cos.acos();
            cuts.extend([u, TAU - u]);
        }
    }
    for b in [pad, bottom] {
        let sin = (b - y) / r;
        if sin.abs() < 1. {
            let u = sin.asin();
            cuts.extend([u.rem_euclid(TAU), TAU / 2. - u]);
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|u, v| (*u - *v).abs() < 1e-8);
    let mut arcs = Vec::new();
    if let Some(start) = cuts.first() {
        cuts.push(*start + TAU);
    }
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let mid = (start + end) / 2.;
        if (end - start) * r < 1. || !inside(x + r * mid.cos(), y + r * mid.sin()) {
            continue;
        }
        arcs.push(format!(
            "arc(pt({x},{y}),{r},{:.7},{:.7})",
            start.to_degrees(),
            (end - start).to_degrees()
        ));
    }
    if stroke.is_some() {
        return Some(arcs);
    }
    let corners = [(0., 0.), (w, 0.), (w, h), (0., h)]
        .into_iter()
        .filter(|(a, b)| (x - a).hypot(y - b) <= r)
        .collect::<Vec<_>>();
    match (&arcs[..], &corners[..]) {
        ([], []) => Some(Vec::new()),
        ([], [_, _, _, _]) => Some(vec![format!("rect(pt(0,0),pt({w},{h}))")]),
        ([arc], []) => Some(vec![format!("path({arc}.steps+[close_path])")]),
        ([arc], [(a, b)]) => Some(vec![format!(
            "path({arc}.steps+[line_to(pt({a},{b})),close_path])"
        )]),
        _ => None,
    }
}

#[test]
fn a_trimmed_ornament_keeps_its_physical_radius() {
    let sheet = (10000., 6000.);
    let right = circle(sheet, (9000., -1000.), 2000., None).unwrap();
    assert_eq!(right.len(), 1);
    assert!(
        right[0].contains("arc(pt(9000,-1000),2000,") && right[0].contains("line_to(pt(10000,0))")
    );
    let left = circle(sheet, (-1000., 3000.), 2000., Some(20)).unwrap();
    assert!(left.iter().all(|s| s.starts_with("arc(")));
    assert_eq!(left.len(), 1);
    assert!(circle(sheet, (-3000., 3000.), 2000., None)
        .unwrap()
        .is_empty());
}
