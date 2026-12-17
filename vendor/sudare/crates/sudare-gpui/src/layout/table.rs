use super::*;
use crate::projection::{Alignment, Column};

const TABLE_MARGIN: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Position {
    pub continuation: bool,
    rule: Option<(Pixels, Pixels, bool, bool)>,
}

impl Position {
    pub(super) fn paint(&self, x: Pixels, y: Pixels, height: Pixels, theme: Theme, window: &mut Window) {
        if let Some((left, width, above, below)) = self.rule {
            for (draw, top) in [(above, y), (below, y + height - px(TABLE_MARGIN + 1.))] {
                if draw {
                    window.paint_quad(fill(
                        Bounds::new(point(x + left, top), size(width, px(1.))),
                        theme.border,
                    ));
                }
            }
        }
    }
}

struct Cell {
    column: Column,
    lines: Vec<Row>,
}

fn column_widths(columns: &[Column], available: Pixels, gaps: Pixels) -> Vec<Pixels> {
    let space = available - gaps;
    let fixed = columns.iter().map(|c| c.width as f32 / 1000.).sum::<f32>();
    let natural = columns.iter().filter(|c| c.width == 0).count();
    // Paragraph widths refer to the full line. Only shrink them when
    // their sum (including gutters) would overflow the manuscript.
    let auto = ((space / available - fixed) / natural.max(1) as f32).max(0.5 / columns.len() as f32);
    let scale = (space / (fixed + auto * natural as f32)).min(available);
    columns
        .iter()
        .map(|c| {
            let share = if c.width == 0 {
                auto
            } else {
                c.width as f32 / 1000.
            };
            scale * share
        })
        .collect()
}

impl Flow {
    // Use the regular editor layout in each cell, including when a click
    // temporarily replaces a formula with its (often longer) TeX source.
    pub(super) fn table(
        &mut self,
        parts: &[Part],
        typesetter: &mut Typesetter<'_>,
    ) -> Option<usize> {
        let end = parts
            .iter()
            .position(|p| matches!(p.block, Block::TableEnd { .. }))?;
        let bottom = matches!(parts[end].block, Block::TableEnd { rule: true });
        let mut starts = Vec::new();
        let mut columns = Vec::new();
        let mut col = 0;
        for (i, part) in parts[..end].iter().enumerate() {
            if let Block::Cell { first, column, rule } = part.block {
                // A composition spanning a separator can temporarily replace
                // its generated marker. Keep those preedit bytes visible.
                if !matches!(part.kind, PartKind::Generated(_)) {
                    return None;
                }
                if first {
                    col = 0;
                }
                if col == columns.len() {
                    columns.push(column);
                }
                starts.push((i, col, rule));
                col += 1;
            }
        }
        let available = (self.width - self.indent).max(px(1.));
        let gap = px(22.).min(available / (4. * columns.len() as f32));
        let gaps = gap * (columns.len() - 1) as f32;
        let budgets = column_widths(&columns, available, gaps);
        let mut widths = vec![px(0.); columns.len()];
        let mut records: Vec<(bool, Vec<Cell>)> = Vec::new();
        for (index, &(start, col, rule)) in starts.iter().enumerate() {
            if col == 0 {
                records.push((rule, Vec::new()));
            }
            let stop = starts.get(index + 1).map_or(end, |s| s.0);
            let body = &parts[start + 1..stop];
            let column = columns[col];
            let mut lines = if body.is_empty() {
                vec![Row::new(parts[start].span.end)]
            } else {
                DocumentLayout::new(body, budgets[col], self.wrap, self.theme, typesetter, true)
                    .rows
            };
            for line in &mut lines {
                // Allow indivisible formulas to widen a column in every row.
                line.alignment = None;
                widths[col] = widths[col].max(line.x + line.width);
                if let Some((x, tag)) = &line.tag {
                    widths[col] = widths[col].max(*x + tag.width);
                }
            }
            if column.width != 0 {
                widths[col] = widths[col].max(budgets[col]);
            }
            records.last_mut()?.1.push(Cell { column, lines });
        }
        let width = widths.iter().copied().fold(gaps, |a, b| a + b);
        let left = self.indent + ((available - width) / 2.).max(px(0.));
        let count = records.len();
        self.break_block(parts[0].span.start);
        self.rows.pop();
        for (index, (rule, cells)) in records.into_iter().enumerate() {
            let mut lines: Vec<Vec<Row>> = Vec::new();
            let mut x = left;
            for (cell, &w) in cells.into_iter().zip(&widths) {
                for (i, mut row) in cell.lines.into_iter().enumerate() {
                    if i == lines.len() {
                        lines.push(Vec::new());
                    }
                    row.x = x + match cell.column.alignment {
                        Alignment::Left => row.x,
                        Alignment::Center => (w - row.width) / 2.,
                        Alignment::Right => w - row.width,
                    };
                    if let Some((offset, _)) = &mut row.tag {
                        *offset += x;
                    }
                    lines[i].push(row);
                }
                x += w + gap;
            }
            let last = lines.len() - 1;
            for (i, line) in lines.into_iter().enumerate() {
                let ascent = line.iter().map(|r| r.ascent).fold(px(0.), Pixels::max) + px(5.);
                let final_line = index + 1 == count && i == last;
                let descent = line.iter().map(|r| r.descent).fold(px(0.), Pixels::max)
                    + px(3. + if final_line { TABLE_MARGIN } else { 0. });
                for (j, mut row) in line.into_iter().enumerate() {
                    row.ascent = ascent;
                    row.descent = descent;
                    row.cell = Some(Position {
                        continuation: j > 0,
                        rule: (j == 0).then_some((left, width, i == 0 && rule, final_line && bottom)),
                    });
                    self.rows.push(row);
                }
            }
        }
        self.block_end = true;
        Some(end + 1)
    }
}
