use crate::{BoxNode, Rect, SourceRange};
use sudare_core::SourceEdit;

/// A path belongs to one immutable box tree. Discard it whenever source changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    path: Vec<usize>,
}
impl Selection {
    pub fn hit(root: &BoxNode, x: f64, y: f64) -> Option<Self> {
        Some(Self {
            path: root.hit_test(x, y)?,
        })
    }
    pub fn from_path(root: &BoxNode, path: Vec<usize>) -> Option<Self> {
        root.at_path(&path)?;
        Some(Self { path })
    }
    pub fn path(&self) -> &[usize] {
        &self.path
    }
    pub fn range(&self, root: &BoxNode) -> Option<SourceRange> {
        Some(root.at_path(&self.path)?.span)
    }
    /// Grow to the nearest ancestor with a distinct range; braces are a real step.
    pub fn grow(&mut self, root: &BoxNode) -> bool {
        let old = self.range(root);
        while !self.path.is_empty() {
            self.path.pop();
            if self.range(root) != old {
                return true;
            }
        }
        false
    }
    /// One enclosing rectangle for a structural box (numerator, script, etc.).
    pub fn rectangles(&self, root: &BoxNode) -> Vec<Rect> {
        root.at_path(&self.path)
            .filter(|b| b.rect.width > 0. && b.rect.height > 0.)
            .map(|b| vec![b.rect])
            .unwrap_or_default()
    }
    /// Same pre-edit half-open UTF-8 semantics as sudare-core edit events.
    pub fn replacement(&self, root: &BoxNode, text: String) -> Option<SourceEdit> {
        Some(SourceEdit {
            range: self.range(root)?,
            replacement: text,
        })
    }
}

/// Project a source selection onto the largest fully selected painted boxes.
/// Partially selected atoms are highlighted as a whole.
pub fn source_selection_rects(root: &BoxNode, range: SourceRange) -> Vec<Rect> {
    fn collect(node: &BoxNode, range: SourceRange, out: &mut Vec<Rect>) {
        if !painted(node) || node.span.end <= range.start || range.end <= node.span.start {
            return;
        }
        if range.start <= node.span.start && node.span.end <= range.end
            || !node.children.iter().any(painted)
        {
            out.push(node.rect);
        } else {
            for child in &node.children {
                collect(child, range, out);
            }
        }
    }

    let mut out = Vec::new();
    if range.start < range.end {
        collect(root, range, &mut out);
    }
    out
}

/// Project a source caret to a painted atom or to an empty editing slot.
/// Bytes occupied by unpainted syntax resolve to an adjacent boundary.
pub fn source_caret_rect(root: &BoxNode, source: &str, offset: usize) -> Option<Rect> {
    fn empty_slot(node: &BoxNode, offset: usize) -> bool {
        let span = node.span;
        span.start <= offset
            && offset <= span.end
            && node.rect.height == 0.
            && matches!(
                node.kind,
                crate::Kind::Row | crate::Kind::Group | crate::Kind::MatrixCell
            )
    }

    fn closest<'a>(node: &'a BoxNode, offset: usize, best: &mut Option<&'a BoxNode>) -> bool {
        let mut has_stop = false;
        for child in &node.children {
            has_stop |= closest(child, offset, best);
        }
        if !has_stop && (painted(node) || empty_slot(node, offset)) {
            let score = |node: &BoxNode| {
                let span = node.span;
                (
                    offset.abs_diff(offset.clamp(span.start, span.end)),
                    !empty_slot(node, offset),
                    span.start != offset,
                )
            };
            if best.is_none_or(|best| score(node) < score(best)) {
                *best = Some(node);
            }
            has_stop = true;
        }
        has_stop
    }

    let mut best = None;
    closest(root, offset, &mut best);
    let node = best?;
    let span = node.span;
    let total = span.slice(source)?.chars().count().max(1);
    let column = source
        .get(span.start..offset.clamp(span.start, span.end))?
        .chars()
        .count();
    let mut caret = Rect {
        x: node.rect.x + node.rect.width * column as f64 / total as f64,
        width: 0.,
        ..node.rect
    };
    if empty_slot(node, offset) {
        caret.y -= 0.45;
        caret.height = 0.6;
    }
    Some(caret)
}

fn painted(node: &BoxNode) -> bool {
    node.kind != crate::Kind::Syntax && node.rect.height > 0.
}
