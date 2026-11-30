use fuzukue_proto::{SourceCardSpan, SourceRange};
use gpui_kit::base::input::{Rope, RopeExt as _};

use super::*;
use crate::{materials::relative_path, source::SourceCenter};

#[derive(Default)]
pub(super) struct ViewSync {
    source_arrival: Option<SourceArrival>,
    edit_arrival: Option<ListOffset>,
    pub(super) edit_jump: Option<EditJump>,
}

struct SourceArrival {
    id: u64,
    position: SourceArrivalPosition,
}

#[derive(Clone, Copy)]
enum SourceArrivalPosition {
    Existing(Pixels),
    Centered,
}

impl SourceArrival {
    fn unchanged(&self, this: &Workbench, cx: &App) -> bool {
        if this.source.active_id() != Some(self.id) {
            return false;
        }
        let Some(editor) = this.source.active_editor() else { return true };
        let editor = editor.read(cx);
        let baseline = match self.position {
            SourceArrivalPosition::Existing(offset) => Some(offset),
            SourceArrivalPosition::Centered => editor.centered_vertical_offset(),
        };
        baseline.is_none_or(|offset| offset == editor.scroll_offset().y)
    }
}

pub(super) enum EditJump {
    Find(String, usize, Rope),
    Measure { key: String, seeded: bool },
    Settling,
}

fn span_path(root: &str, span: &str) -> Option<String> {
    if span.starts_with('/') {
        return None;
    }
    let mut parts: Vec<_> = root.split('/').collect();
    parts.pop();
    for part in span.split('/') {
        match part {
            "." | "" => {}
            ".." => { parts.pop()?; }
            part => parts.push(part),
        }
    }
    relative_path(&parts.join("/"))
}

fn span_location(root: &str, span: &SourceCardSpan) -> Option<(String, usize)> {
    Some((span_path(root, &span.path)?, span.range.start))
}

fn span_at_body_offset(spans: &[SourceCardSpan], mut offset: usize) -> Option<(&SourceCardSpan, usize)> {
    for span in spans {
        let length = span.range.end.saturating_sub(span.range.start);
        if offset < length {
            return Some((span, span.range.start + offset));
        }
        offset -= length;
    }
    None
}

fn line_distance(text: &Rope, line: usize, range: SourceRange) -> usize {
    let first = text.offset_to_point(range.start).row;
    let last = text.offset_to_point(range.end.saturating_sub(1).max(range.start)).row;
    line.abs_diff(line.clamp(first, last))
}

fn distance_to_bounds(y: Pixels, top: Pixels, bottom: Pixels) -> Pixels {
    (y.clamp(top, bottom) - y).abs()
}

impl Book {
    fn source_at_edit_center(&self, cx: &App) -> Option<(String, usize)> {
        let y = self.list.viewport_bounds().center().y;
        let index = self.list.visible_item_range()
            .filter(|index| *index < self.rows.len())
            .filter_map(|index| self.list.bounds_for_item(index).map(|bounds| {
                (index, distance_to_bounds(y, bounds.top(), bounds.bottom()))
            }))
            .min_by(|a, b| f32::from(a.1).total_cmp(&f32::from(b.1)))
            .map_or_else(|| self.list.logical_scroll_top().item_ix.min(self.rows.len().saturating_sub(1)), |(index, _)| index);
        let row = self.rows.get(index)?;
        if let Some(body) = self.bodies.get(&row.key).filter(|_| self.has_current_body(&row.key)) {
            let state = body.view.read(cx);
            if let Some((span, offset)) = state.source_range_near_y(y)
                .and_then(|range| body.display.tex_range(range))
                .and_then(|range| span_at_body_offset(&body.source.spans, range.start))
            {
                return Some((span_path(&self.root, &span.path)?, offset));
            }
        }
        if let Some(location) = row.first_span.as_ref().and_then(|span| span_location(&self.root, span)) {
            return Some(location);
        }
        self.rows.iter().enumerate()
            .filter_map(|(other, row)| {
                let location = span_location(&self.root, row.first_span.as_ref()?)?;
                Some((index.abs_diff(other), location))
            })
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, location)| location)
    }

    fn edit_row_for_source(&self, path: &str, line: usize, text: &Rope) -> Option<usize> {
        let mut nearest = None;
        let mut first_mapped = None;
        for (index, row) in self.rows.iter().enumerate() {
            let body = self.bodies.get(&row.key).filter(|_| self.has_current_body(&row.key));
            let (first, rest) = match body {
                Some(body) if !body.source.spans.is_empty() => {
                    (body.source.spans.first(), &body.source.spans[1..])
                }
                _ => (row.first_span.as_ref(), row.extra_spans.as_slice()),
            };
            let spans = first.into_iter().chain(rest);
            for span in spans {
                let Some(span_path) = span_path(&self.root, &span.path) else { continue };
                first_mapped.get_or_insert(index);
                if span_path != path {
                    continue;
                }
                let distance = line_distance(text, line, span.range);
                if distance == 0 {
                    return Some(index);
                }
                if nearest.is_none_or(|(best, _)| distance < best) {
                    nearest = Some((distance, index));
                }
            }
        }
        nearest.map(|(_, index)| index).or(first_mapped)
    }
}

impl Workbench {
    pub(crate) fn freeze_source_arrival(&mut self, cx: &App) {
        let Some(arrival) = self.source_cards.book.as_mut()
            .and_then(|book| book.view_sync.source_arrival.as_mut())
            .filter(|arrival| matches!(arrival.position, SourceArrivalPosition::Centered))
        else { return };
        if self.source.active_id() == Some(arrival.id) {
            if let Some(editor) = self.source.active_editor() {
                let editor = editor.read(cx);
                let offset = editor.centered_vertical_offset().unwrap_or_else(|| editor.scroll_offset().y);
                arrival.position = SourceArrivalPosition::Existing(offset);
            }
        }
    }

    pub(super) fn show_source_cards(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.tex_document().map(|doc| doc.root.clone()) else { return };
        self.capture_material_positions(cx);
        let book = self.source_cards.book.as_ref().filter(|book| book.root == root);
        let unchanged_source = book.and_then(|book| book.view_sync.source_arrival.as_ref())
            .filter(|arrival| arrival.unchanged(self, cx))
            .map(|arrival| arrival.position);
        let edit_target = (shown && unchanged_source.is_none())
            .then(|| self.source.center_line(cx)).flatten();
        let unchanged_edit = book.is_some_and(|book| {
            book.view_sync.edit_jump.is_some()
                || book.view_sync.edit_arrival == Some(book.list.logical_scroll_top())
        });
        let source_target = book.filter(|_| !shown && !unchanged_edit)
            .and_then(|book| book.source_at_edit_center(cx));

        self.source.tex.line_open = false;
        self.set_manuscript_cards_selected(root.clone(), shown, cx);
        if shown {
            self.sync_source_cards(window, cx);
            if let Some(book) = self.source_cards.book.as_mut().filter(|book| book.root == root) {
                if let Some((path, line, text)) = edit_target {
                    book.view_sync.edit_jump = Some(EditJump::Find(path, line, text));
                    book.view_sync.edit_arrival = None;
                } else if book.view_sync.edit_jump.is_none() {
                    book.view_sync.edit_arrival = Some(book.list.logical_scroll_top());
                }
            }
            self.paper_focus.focus(window, cx);
        } else {
            if !unchanged_edit {
                self.cancel_tex_forward();
            }
            let position = if let Some((path, offset)) = source_target {
                self.materials.narrow_tex = false;
                self.open_synced_tex(path, SourceCenter::MappedByte(offset), window, cx);
                SourceArrivalPosition::Centered
            } else {
                let centered = self.source.active_id().is_some_and(|id| {
                    if !crate::materials::split_hidden(window) || !self.materials.narrow_tex {
                        self.select_source(id, window, cx);
                    }
                    self.apply_source_center(id, window, cx)
                });
                if !centered && !unchanged_edit {
                    if let Some((_, line, _)) = self.source.center_line(cx) {
                        self.request_tex_forward(line + 1, false);
                    }
                }
                if centered || matches!(unchanged_source, Some(SourceArrivalPosition::Centered)) {
                    SourceArrivalPosition::Centered
                } else {
                    let offset = self.source.active_editor()
                        .map_or(px(0.), |editor| editor.read(cx).scroll_offset().y);
                    SourceArrivalPosition::Existing(offset)
                }
            };
            if let Some(book) = self.source_cards.book.as_mut().filter(|book| book.root == root) {
                book.view_sync.source_arrival = self.source.active_id().map(|id| SourceArrival { id, position });
            }
        }
        cx.notify();
    }

    pub(super) fn finish_edit_center(&mut self, root: &str, cx: &mut Context<Self>) {
        if !self.source_cards_visible() {
            return;
        }
        let Some(book) = self.source_cards.book.as_mut().filter(|book| book.root == root) else { return };
        if book.list.is_scrollbar_dragging() {
            book.view_sync.edit_jump = None;
            return;
        }
        if !book.ready && book.issue.is_none() {
            return;
        }
        let Some(jump) = book.view_sync.edit_jump.take() else { return };
        let (key, seeded) = match jump {
            EditJump::Find(path, line, text) => {
                let Some(index) = book.edit_row_for_source(&path, line, &text) else {
                    book.view_sync.edit_arrival = Some(book.list.logical_scroll_top());
                    return;
                };
                (book.rows[index].key.clone(), false)
            }
            EditJump::Measure { key, seeded } => (key, seeded),
            EditJump::Settling => {
                book.view_sync.edit_arrival = Some(book.list.logical_scroll_top());
                return;
            }
        };
        let Some(index) = book.rows.iter().position(|row| row.key == key) else { return };
        let viewport = book.list.viewport_bounds();
        let bounds = book.list.bounds_for_item(index).filter(|bounds| {
            bounds.bottom() >= viewport.top() && bounds.top() <= viewport.bottom()
        });
        let measured = book.has_current_body(&key) || book.failed_bodies.contains(&key) || book.issue.is_some();
        if let Some(bounds) = bounds.filter(|_| measured) {
            let y = book.bodies.get(&key)
                .map(|body| body.view.read(cx).bounds())
                .filter(|body| body.size.height > px(0.))
                .unwrap_or(bounds)
                .center().y;
            let current = -book.list.scroll_px_offset_for_scrollbar().y;
            let max = book.list.max_offset_for_scrollbar().y;
            let target = (current + y - viewport.center().y).clamp(px(0.), max);
            book.list.scroll_by(target - current);
            book.view_sync.edit_jump = Some(EditJump::Settling);
            cx.notify();
        } else {
            if bounds.is_none() && !seeded {
                book.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
                cx.notify();
            }
            book.view_sync.edit_jump = Some(EditJump::Measure { key, seeded: seeded || bounds.is_none() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_map_across_files_and_nearest_lines_ignore_line_length() {
        let spans = [
            SourceCardSpan { path: "chapters/start.tex".into(), range: SourceRange { start: 80, end: 100 } },
            SourceCardSpan { path: "../shared/end.tex".into(), range: SourceRange { start: 5, end: 14 } },
        ];
        let (span, offset) = span_at_body_offset(&spans, 23).unwrap();
        assert_eq!(offset, 8);
        assert_eq!(span_path("drafts/main.tex", &span.path).as_deref(), Some("shared/end.tex"));
        assert_eq!(span_path("main.tex", "../outside.tex"), None);
        assert_eq!(span_path("main.tex", "C:/outside.tex"), None);
        assert!(span_at_body_offset(&spans, 29).is_none());

        let text = Rope::from("first\nvery long second line\n\nfourth\n");
        let first = SourceRange { start: 0, end: 6 };
        let fourth = SourceRange { start: 29, end: 36 };
        assert_eq!(line_distance(&text, 1, first), 1);
        assert_eq!(line_distance(&text, 2, first), 2);
        assert_eq!(line_distance(&text, 2, fourth), 1);
        assert_eq!(line_distance(&text, 3, fourth), 0);
    }
}
