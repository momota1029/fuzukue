//! Measure display-only advances at source boundaries. A gap belongs to a
//! visual row only if both neighbors fit on that row.
use super::{MeasuredWrap, WrappingIndent, measured_wrap};
use gpui::{Pixels, px};
use std::ops::Range;

pub(super) fn wrap(
    text: &str,
    width: Pixels,
    indent: WrappingIndent,
    metrics: &[(Range<usize>, Pixels)],
    mut measure: impl FnMut(Range<usize>, &[(Range<usize>, Pixels)]) -> Pixels,
) -> MeasuredWrap {
    // Derive line-break opportunities from visible graphemes. A concealed
    // marker cannot break in two or occupy a row by itself. Only lines with
    // replacements need a temporary string and a map back to source offsets.
    let mut visible = String::new();
    let mut offsets = Vec::new();
    let mut cursor = 0;
    for (range, advance) in metrics {
        if range.is_empty() {
            continue;
        }
        visible.push_str(&text[cursor..range.start]);
        if *advance > px(0.) {
            visible.push('\u{fffc}');
        }
        cursor = range.end;
        offsets.push((visible.len(), cursor));
    }
    let projected = if offsets.is_empty() {
        text
    } else {
        visible.push_str(&text[cursor..]);
        &visible
    };
    let source_offset = |index: usize| {
        let count = offsets.partition_point(|&(at, _)| at <= index);
        if count == 0 || index == 0 {
            return index;
        }
        let (at, source) = offsets[count - 1];
        source + (index - at)
    };
    let mut result = measured_wrap(projected, width, indent, |row| {
        let mut start = source_offset(row.start);
        let end = source_offset(row.end);
        let mut width = px(0.);
        // Match layout_lines: empty ranges at *either* edge are excluded.
        let mut first = metrics.partition_point(|(range, _)| range.end <= start);
        let last = metrics.partition_point(|(range, _)| range.start < end);
        for i in first..last {
            let (range, advance) = &metrics[i];
            if range.is_empty() {
                continue;
            }
            if start < range.start {
                width += measure(start..range.start, &metrics[first..i]);
            }
            width += *advance;
            start = range.end;
            first = i + 1;
        }
        if start < end {
            width += measure(start..end, &metrics[first..last]);
        }
        width
    });
    for boundary in &mut result.boundaries {
        boundary.ix = source_offset(boundary.ix);
    }
    result
}
