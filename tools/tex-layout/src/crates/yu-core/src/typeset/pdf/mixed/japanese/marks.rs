//! Inline rules stay attached to the paragraph and break at the same
//! shaped clusters as its text. Formulae count as individual objects.
use super::super::{DiagramPath, Page, runs::Shaped};
use super::{BlockStyle, Error, Layout, Row};
use krilla::geom::Point;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Line {
    Under,
    Double,
    Wave,
    Strike,
}
impl Layout {
    pub fn line_mark(
        &mut self,
        paragraph: usize,
        byte: usize,
        tag: &str,
    ) -> Result<(), &'static str> {
        let style = match tag {
            "end" => {
                let (at, a, style) = self.open_lines.pop().ok_or("unmatched line end")?;
                if at != paragraph || byte < a {
                    return Err("rule crosses a paragraph");
                }
                if a != byte {
                    self.blocks
                        .entry(at)
                        .or_default()
                        .lines
                        .push((a, byte, style));
                }
                return Ok(());
            }
            "under" => Line::Under,
            "double" => Line::Double,
            "wave" => Line::Wave,
            "strike" => Line::Strike,
            _ => return Err("invalid inline rule"),
        };
        if self.open_lines.len() > 64 {
            return Err("too many nested rules");
        }
        self.open_lines.push((paragraph, byte, style));
        Ok(())
    }
}
impl BlockStyle {
    pub(in super::super) fn draw_lines(
        &self,
        canvas: &mut dyn Page,
        row: &Row,
        runs: &Shaped,
        x: impl Fn(usize) -> f32,
        y: f32,
        em: f32,
    ) -> Result<(), Error> {
        if self.lines.is_empty() {
            return Ok(());
        }
        let items = &runs.glyphs.items[row.glyphs.clone()];
        let first = row.glyphs.start;
        for &(a, b, style) in &self.lines {
            let i = first + items.partition_point(|g| g.text_range.end <= a);
            let j = first + items.partition_point(|g| g.text_range.start < b);
            if i >= j {
                continue;
            }
            let w = x(j) - x(i);
            if w <= 0.0 {
                continue;
            }
            let pos = runs.colors.partition_point(|&(k, _)| k <= i);
            let ink = runs.colors[..pos].last().map_or([0; 3], |&(_, c)| c);
            let thick = em * 0.04;
            let base = y + if style == Line::Strike {
                -0.25 * em
            } else {
                0.26 * em
            };
            if style == Line::Wave {
                let count = ((w / (em * 0.12)).round() as usize).clamp(2, 8192);
                let points = (0..=count)
                    .map(|k| {
                        [
                            w * k as f32 / count as f32,
                            if k % 2 == 0 { 0. } else { 0.10 * em },
                        ]
                    })
                    .collect();
                canvas.diagram_path(
                    Point::from_xy(x(i), base),
                    &DiagramPath {
                        points,
                        closed: false,
                        width: thick,
                        ink,
                        fill: None,
                        dash: None,
                    },
                )?;
            } else {
                canvas.rule(x(i), base, w, thick, ink)?;
                if style == Line::Double {
                    canvas.rule(x(i), base + 0.12 * em, w, thick, ink)?;
                }
            }
        }
        Ok(())
    }
}
