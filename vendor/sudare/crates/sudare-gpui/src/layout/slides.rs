use super::*;
use crate::{
    Beamer, SourceEdit,
    slides::{Deck, Kind},
};
type Rect = Bounds<Pixels>;

#[derive(Clone, Copy)]
pub(crate) struct Tile {
    rect: Rect,
    handle: Option<Rect>,
    frame: usize,
    content_width: Pixels,
}

pub(crate) struct Board {
    deck: Rc<Deck>,
    config: Beamer,
    tiles: Vec<Tile>,
    scale: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct Drag {
    pub index: usize,
    pub start: Point<Pixels>,
    pub now: Point<Pixels>,
}

impl DocumentLayout {
    pub(super) fn slides(
        parts: &[Part],
        width: Pixels,
        theme: Theme,
        typesetter: &mut Typesetter<'_>,
        (deck, config): &(Rc<Deck>, Beamer),
    ) -> Self {
        // Reserve the right margin for whole-frame dragging. Each column has
        // its own flow cursor. Absolute objects never advance either cursor.
        let paper = (width - px(44.)).max(px(360.));
        let scale = paper / px(config.width_mm);
        let mut tiles: Vec<Tile> = Vec::new();
        let mut rows = Vec::new();
        let mut frame = 0;
        let mut top = px(0.);
        let mut bottom = px(0.);
        let mut flow = px(0.);
        let mut column_top = px(0.);
        let mut previous = 0.;
        for (i, u) in deck.0.iter().enumerate() {
            if u.kind == Kind::Frame {
                if i > 0 {
                    tiles[frame].rect.size.height = bottom - top;
                    top = bottom + px(22.);
                }
                frame = i;
                bottom = top + px(config.height_mm * scale);
                flow = top + px(12.);
                column_top = flow;
                previous = 0.;
            }
            let (left, fraction) = u.column;
            if left > previous {
                flow = column_top
            }
            if left == 0. && previous > 0. {
                flow = tiles[frame..]
                    .iter()
                    .skip(1)
                    .filter(|t| t.handle.is_some())
                    .map(|t| t.rect.bottom() + px(6.))
                    .fold(flow, Pixels::max)
            }
            previous = left;
            let item = matches!(u.kind, Kind::Item(_));
            let inset = if item { px(22.) } else { px(0.) };
            let (x, y, w) = match u.kind {
                Kind::Free(p) => (px(p.x * scale), top + px(p.y * scale), px(p.width * scale)),
                _ => (
                    (paper - px(12.)) * left + px(50.) + inset,
                    flow,
                    ((paper - px(12.)) * fraction - px(52.) - inset).max(px(32.)),
                ),
            };
            let mut h = px(0.);
            let mut content_width = px(44.);
            for span in u.visible() {
                let start = parts.partition_point(|p| p.span.end <= span.start);
                let end = parts.partition_point(|p| p.span.start < span.end);
                let mut sub = Self::new(&parts[start..end], w, true, theme, typesetter, false);
                for r in &mut sub.rows {
                    content_width = content_width.max(r.x + r.width + px(8.));
                    r.top += y + h;
                    r.x += x;
                }
                rows.extend(sub.rows);
                h += sub.size.height;
            }
            h = h.max(px(44.));
            let rect = Bounds::new(point(x, y), size(w, h));
            let handle = match u.kind {
                Kind::Frame | Kind::Title => None,
                _ => Some(Bounds::new(
                    point((x - px(44.) - inset).max(px(0.)), y),
                    size(px(44.), px(44.)),
                )),
            };
            tiles.push(Tile {
                rect: if frame == i {
                    Bounds::new(point(px(0.), top), size(paper, px(0.)))
                } else {
                    rect
                },
                handle,
                frame,
                content_width,
            });
            if !matches!(u.kind, Kind::Free(_)) && !(u.kind == Kind::Frame && u.title.is_none()) {
                if fraction == 1. {
                    column_top = y + h + px(6.);
                }
                flow = y + h + px(6.);
            }
            bottom = bottom.max(y + h + px(12.));
        }
        tiles[frame].rect.size.height = bottom - top;
        // A paragraph leaving flow may share its old left handle with the
        // next paragraph. Offer the free handle at the opposite edge instead.
        for i in 0..tiles.len() {
            if !matches!(deck.0[i].kind, Kind::Free(_)) {
                continue;
            }
            let r = tiles[i].rect;
            let right = tiles[tiles[i].frame].rect.right();
            let free = |pos: Point<Pixels>| {
                let h = Bounds::new(pos, size(px(44.), px(44.)));
                (h.left() >= px(0.)
                    && h.right() <= right
                    && !tiles.iter().enumerate().any(|(j, t)| {
                        i != j
                            && t.frame == tiles[i].frame
                            && t.handle.is_some_and(|other| other.intersects(&h))
                    }))
                .then_some(h)
            };
            tiles[i].handle = free(r.origin - point(px(44.), px(0.)))
                .or_else(|| free(point(r.right(), r.top())))
                .or_else(|| free(point(right - px(44.), r.top())));
        }
        let board = Board {
            deck: deck.clone(),
            config: config.clone(),
            tiles,
            scale,
        };
        Self {
            rows,
            source_order: Vec::new(),
            size: size(paper + px(44.), bottom),
            theme,
            board: Some(board),
        }
    }

    pub(crate) fn board(&self) -> Option<&Board> {
        self.board.as_ref()
    }
}

impl Board {
    fn handle(&self, i: usize) -> Option<Rect> {
        let t = self.tiles[i];
        match self.deck.0[i].kind {
            Kind::Frame => Some(Bounds::new(
                point(t.rect.right(), t.rect.top()),
                size(px(44.), t.rect.size.height),
            )),
            Kind::Free(_) if !self.config.absolute => None,
            _ => t.handle,
        }
    }
    pub(crate) fn hit(&self, p: Point<Pixels>) -> Option<usize> {
        let mut hits = (0..self.tiles.len()).filter(|&i| self.handle(i).is_some_and(|r| r.contains(&p)));
        let i = hits.next()?;
        hits.next().is_none().then_some(i)
    }
    fn target(&self, d: Drag) -> Option<(usize, bool)> {
        let from = &self.deck.0[d.index];
        let mut hits = self.tiles.iter().enumerate().filter(|(i, t)| {
            d.index != *i
                && from.compatible(&self.deck.0[*i])
                && (t.rect.contains(&d.now) || self.handle(*i).is_some_and(|r| r.contains(&d.now)))
        });
        let (i, t) = hits.next()?;
        let swap = from.kind != Kind::Frame && d.now.x >= t.rect.center().x;
        hits.next().is_none().then_some((i, swap))
    }
    fn position(&self, d: Drag) -> Option<Rect> {
        let t = self.tiles[d.index];
        let mut r = t.rect;
        r.origin += d.now - d.start;
        let paper = self.tiles[t.frame].rect;
        (r.left() >= px(0.)
            && r.right() <= paper.right() + px(0.01)
            && r.top() >= paper.top()
            && r.bottom()
                <= paper
                    .bottom()
                    .min(paper.top() + px(self.config.height_mm * self.scale)))
        .then_some(r)
    }
    pub(crate) fn edit(&self, d: Drag, source: &str) -> Option<SourceEdit> {
        if let Kind::Free(p) = self.deck.0[d.index].kind {
            let r = self.position(d)?;
            let top = self.tiles[self.tiles[d.index].frame].rect.top();
            // Validate ownership of the whole object, including its body.
            let range = self.deck.0[d.index].span;
            let mut replacement = range.slice(source)?.to_owned();
            replacement.replace_range(
                p.coordinates.start - range.start..p.coordinates.end - range.start,
                &format!(
                    "{:.3}mm,{:.3}mm",
                    r.left() / px(self.scale),
                    (r.top() - top) / px(self.scale)
                ),
            );
            return Some(SourceEdit { range, replacement });
        }
        let (b, swap) = self.target(d)?;
        self.deck.reorder(source, d.index, b, swap)
    }
    pub(crate) fn convert(&self, i: usize, source: &str) -> Option<SourceEdit> {
        let u = self.deck.0.get(i)?;
        if !self.config.absolute || !u.can_float() {
            return None;
        }
        let t = self.tiles[i];
        let top = self.tiles[t.frame].rect.top();
        let r = t.rect;
        if r.bottom() > top + px(self.config.height_mm * self.scale) {
            return None;
        }
        let nl = if source.contains("\r\n") { "\r\n" } else { "\n" };
        let original = u.span.slice(source)?;
        Some(SourceEdit {
            range: u.span,
            replacement: format!(
                "\\begin{{textblock*}}{{{:.3}mm}}({:.3}mm,{:.3}mm){nl}{original}{nl}\\end{{textblock*}}",
                t.content_width.min(r.size.width) / px(self.scale),
                r.left() / px(self.scale),
                (r.top() - top) / px(self.scale)
            ),
        })
    }
    pub(super) fn paint(
        &self,
        origin: Point<Pixels>,
        theme: Theme,
        selected: Option<usize>,
        read_only: bool,
        drag: Option<Drag>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let paint = |mut r: Rect, c, window: &mut Window| {
            r.origin += origin;
            window.paint_quad(fill(r, c));
        };
        let mut number = 0;
        for (i, t) in self.tiles.iter().enumerate() {
            let kind = self.deck.0[i].kind;
            let r = t.rect;
            if kind == Kind::Frame {
                number += 1;
                paint(
                    Bounds::new(point(r.left(), r.bottom()), size(r.size.width, px(3.))),
                    theme.border,
                    window,
                );
                paint(
                    Bounds::new(r.origin, size(r.size.width, px(3.))),
                    theme.heading,
                    window,
                );
            } else if selected == Some(i) {
                paint(r, theme.selection, window);
            } else if matches!(kind, Kind::Block | Kind::Free(_)) {
                paint(r, theme.preview_background, window);
                paint(
                    Bounds::new(r.origin - point(px(4.), px(0.)), size(px(3.), r.size.height)),
                    theme.heading,
                    window,
                );
            }
            if let Some(h) = self.handle(i).filter(|_| !read_only) {
                paint(
                    h,
                    if selected == Some(i) {
                        theme.selection
                    } else {
                        theme.source_background
                    },
                    window,
                );
                let label = match kind {
                    Kind::Frame => number.to_string(),
                    Kind::Free(_) => "+".into(),
                    _ => "≡".into(),
                };
                if let Content::Text { line, .. } = shape_with_font(
                    &label,
                    TextStyle::Prose,
                    theme,
                    window,
                    window.text_style().font(),
                ) {
                    let _ = line.paint(
                        origin + h.origin + point(px(12.), px(8.)),
                        px(26.),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            if let Kind::Item(n) = kind {
                let label = if n == 0 {
                    "•".into()
                } else {
                    format!("{n}.")
                };
                if let Content::Text { line, .. } = shape_with_font(
                    &label,
                    TextStyle::Prose,
                    theme,
                    window,
                    window.text_style().font(),
                ) {
                    let _ = line.paint(
                        origin + r.origin - point(px(21.), px(0.)),
                        px(24.),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        }
        if let Some(d) = drag {
            let mark = if matches!(self.deck.0[d.index].kind, Kind::Free(_)) {
                self.position(d)
            } else {
                self.target(d).map(|(i, swap)| {
                    let r = self.tiles[i].rect;
                    if swap {
                        r
                    } else {
                        Bounds::new(
                            point(r.left(), if i > d.index { r.bottom() } else { r.top() }),
                            size(r.size.width, px(5.)),
                        )
                    }
                })
            };
            if let Some(r) = mark {
                paint(
                    r,
                    if r.size.height == px(5.) {
                        theme.cursor
                    } else {
                        theme.selection
                    },
                    window,
                )
            }
        }
    }
}
