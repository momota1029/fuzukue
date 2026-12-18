//! A visual row whose offsets remain in source UTF-8 bytes.
use gpui::{App, Pixels, Point, ShapedLine, SharedString, TextAlign, Window, point, px};
use std::ops::Range;

pub(crate) struct InlineFragment {
    pub(crate) range: Range<usize>,
    pub(crate) x: Pixels,
    pub(crate) width: Pixels,
    pub(crate) text: Option<ShapedLine>,
    pub(crate) code: Option<std::rc::Rc<crate::text::InlineCodeStyle>>,
}

impl InlineFragment {
    fn text_x(&self) -> Pixels {
        self.x + self.code.as_ref().map_or(px(0.), |code| code.insets.left)
    }

    fn text_index(&self, line: &ShapedLine, x: Pixels) -> usize {
        let x = x - self.text_x();
        let index = line.closest_index_for_x(x);
        // GPUI's last-glyph midpoint shortcut only covers a one-byte line.
        // The left half of an isolated Japanese glyph must still hit its start.
        if self.code.is_some()
            && index == line.len
            && let Some(last) = line.runs.iter().rev().find_map(|run| run.glyphs.last())
            && x < (last.position.x + line.width) / 2.
        {
            return last.index;
        }
        index
    }
}

pub(crate) struct InputLine {
    pub(crate) len: usize,
    pub(crate) width: Pixels,
    pub(crate) text: SharedString,
    content: Content,
}
// Keep the ordinary shaped row inline: boxing it would add an allocation to
// every existing plain-text row. Only token rows allocate fragment storage.
#[allow(clippy::large_enum_variant)]
enum Content {
    Text(ShapedLine),
    Inline(Vec<InlineFragment>),
}
impl From<ShapedLine> for InputLine {
    fn from(line: ShapedLine) -> Self {
        Self {
            len: line.len,
            width: line.width,
            text: line.text.clone(),
            content: Content::Text(line),
        }
    }
}
impl InputLine {
    pub(crate) fn inline(text: SharedString, fragments: Vec<InlineFragment>) -> Self {
        let width = fragments.last().map_or(px(0.), |f| f.x + f.width);
        Self {
            len: text.len(),
            text,
            width,
            content: Content::Inline(fragments),
        }
    }
    pub(crate) fn hide_source_ranges(&mut self, ranges: &[Range<usize>]) {
        match &mut self.content {
            Content::Text(line) => line.hide_source_ranges(ranges),
            Content::Inline(fragments) => {
                for fragment in fragments {
                    if let Some(line) = &mut fragment.text {
                        let hidden: smallvec::SmallVec<[Range<usize>; 2]> = ranges
                            .iter()
                            .filter_map(|range| {
                                let start = range.start.max(fragment.range.start);
                                let end = range.end.min(fragment.range.end);
                                (start < end).then(|| {
                                    start - fragment.range.start..end - fragment.range.start
                                })
                            })
                            .collect();
                        line.hide_source_ranges(&hidden);
                    }
                }
            }
        }
    }

    pub(crate) fn x_for_index(&self, ix: usize) -> Pixels {
        match &self.content {
            Content::Text(line) => line.x_for_index(ix),
            Content::Inline(fragments) => {
                for f in fragments {
                    if ix < f.range.end || (ix == f.range.end && f.code.is_some()) {
                        return f.text_x()
                            + f.text.as_ref().map_or(
                                if ix <= f.range.start { px(0.) } else { f.width },
                                |line| line.x_for_index(ix.saturating_sub(f.range.start)),
                            );
                    }
                }
                self.width
            }
        }
    }
    pub(crate) fn closest_index_for_x(&self, x: Pixels) -> usize {
        match &self.content {
            Content::Text(line) => line.closest_index_for_x(x),
            Content::Inline(fragments) => {
                for f in fragments {
                    if x <= f.x + f.width {
                        return f.text.as_ref().map_or(
                            if x - f.x < f.width / 2. {
                                f.range.start
                            } else {
                                f.range.end
                            },
                            |line| f.range.start + f.text_index(line, x),
                        );
                    }
                }
                self.len
            }
        }
    }
    pub(crate) fn index_for_x(&self, x: Pixels) -> Option<usize> {
        match &self.content {
            Content::Text(line) => line.index_for_x(x),
            Content::Inline(_) => {
                (x >= px(0.) && x <= self.width).then(|| self.closest_index_for_x(x))
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_pass(pos, height, align, width, false, window, cx);
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_background(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_pass(pos, height, align, width, true, window, cx);
    }
    #[allow(clippy::too_many_arguments)]
    fn paint_pass(
        &self,
        pos: Point<Pixels>,
        height: Pixels,
        align: TextAlign,
        width: Option<Pixels>,
        background: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let paint = |line: &ShapedLine, pos, align, width, window: &mut Window, cx: &mut App| {
            if background {
                let _ = line.paint_background(pos, height, align, width, window, cx);
            } else {
                let _ = line.paint(pos, height, align, width, window, cx);
            }
        };
        match &self.content {
            Content::Text(line) => paint(line, pos, align, width, window, cx),
            Content::Inline(fragments) => {
                let remaining = (width.unwrap_or(self.width) - self.width).max(px(0.));
                let offset = match align {
                    TextAlign::Right => remaining,
                    TextAlign::Center => remaining / 2.,
                    _ => px(0.),
                };
                for f in fragments {
                    if let Some(line) = &f.text {
                        let mut y = px(0.);
                        if let Some(code) = &f.code {
                            if background {
                                code.paint_box(
                                    line,
                                    pos + point(offset + f.x, px(0.)),
                                    height,
                                    window,
                                    cx,
                                );
                                continue;
                            }
                            y = code.baseline_shift(line);
                        }
                        paint(
                            line,
                            pos + point(offset + f.text_x(), y),
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            }
        }
    }
}
