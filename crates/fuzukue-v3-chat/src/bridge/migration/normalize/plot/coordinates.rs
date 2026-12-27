//! The point order is part of the plot. Store each number's byte range so
//! an edit to y need not change x, nearby comments or the author's precision.
use super::{scalar, Point};
use std::ops::Range;

pub(in super::super::super) struct Coordinates {
    pub(super) points: Vec<Point>,
    spans: Vec<Range<usize>>,
}

impl Coordinates {
    pub fn tex(s: &str) -> Option<Self> {
        Self::read(s, false)
    }

    pub fn yumark(s: &str) -> Option<Self> {
        Self::read(s, true)
    }

    fn read(input: &str, yu: bool) -> Option<Self> {
        if input.len() > 32768 {
            return None;
        }
        let mut points = Vec::new();
        let mut spans = Vec::new();
        let mut rest = input.trim();
        while !rest.is_empty() {
            if !yu && rest.starts_with('%') {
                rest = rest
                    .split_once('\n')
                    .map_or("", |(_, after)| after.trim_start());
                continue;
            }
            if points.len() == 256 {
                return None;
            }
            if yu && !points.is_empty() {
                rest = rest.strip_prefix(',')?.trim_start();
            }
            let prefix = if yu { "pt(" } else { "(" };
            let (xy, after) = rest.strip_prefix(prefix)?.split_once(')')?;
            let (x, y) = xy.split_once(',')?;
            points.push((scalar(x)?, scalar(y)?));
            for number in [x.trim(), y.trim()] {
                let start = number.as_ptr().addr() - input.as_ptr().addr();
                spans.push(start..start + number.len());
            }
            rest = after.trim_start();
        }
        (!points.is_empty()).then_some(Self { points, spans })
    }

    // Compare the data, including repeated points, independently of how
    // the containing figure is indented and how the numbers are spelled.
    pub fn key(&self) -> String {
        format!("{:?}", self.points)
    }

    pub fn edits(&self, target: &str) -> Option<Vec<(Range<usize>, String)>> {
        let new = Self::yumark(target)?;
        if self.points.len() != new.points.len() {
            return None;
        }
        let mut changed = Vec::new();
        for (i, (&(a, b), &(x, y))) in self.points.iter().zip(&new.points).enumerate() {
            for (j, (prev, next)) in [(a, x), (b, y)].into_iter().enumerate() {
                if prev.to_bits() != next.to_bits() {
                    changed.push((self.spans[i * 2 + j].clone(), next.to_string()));
                }
            }
        }
        (!changed.is_empty()).then_some(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_spelling_and_comments_when_changing_a_repeated_point() {
        let tex = "  (-1.00,  .50) % (99,12)\r\n    (-1,0.5)   (2, +1.0)";
        let curve = Coordinates::tex(tex).unwrap();
        let yu = "pt(-1, 0.5), pt(-1, 0.5),\n        pt(2, 1)";
        assert_eq!(curve.key(), Coordinates::yumark(yu).unwrap().key());
        let changes = curve.edits("pt(-1, 0.5), pt(-1, 0.625), pt(2, 1)").unwrap();
        assert_eq!(changes.len(), 1);
        let (range, value) = &changes[0];
        assert_eq!(&tex[range.clone()], "0.5");
        assert_eq!(value, "0.625");
        for bad in [
            "pt(1,0)",
            "pt(-1, 0.5), pt(1,0/0), pt(2, 1)",
            "pt(-1,NaN),pt(1,0),pt(2,1)",
        ] {
            assert!(curve.edits(bad).is_none());
        }
    }
}
