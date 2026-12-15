use unicode_segmentation::GraphemeCursor;

use crate::{EditError, Node, NodeKind, SourceEdit, SourceRange};

/// Which side of a shared byte boundary a point belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Affinity {
    Before,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourcePoint {
    pub byte: usize,
    pub affinity: Affinity,
}

impl SourcePoint {
    pub const fn new(byte: usize, affinity: Affinity) -> Self {
        Self { byte, affinity }
    }

    /// Maps a point through an edit in pre-edit coordinates.
    ///
    /// Points inside the replaced range, or at an insertion, follow their affinity.
    /// The exclusive end of a nonempty range follows the suffix.
    pub fn map_edit(self, source: &str, edit: &SourceEdit) -> Result<Self, EditError> {
        edit.range.validate(source)?;
        self.validate(source)?;

        if edit.range.slice(source) == Some(edit.replacement.as_str()) {
            return Ok(self);
        }
        let SourceRange { start, end } = edit.range;
        let replacement_end = start + edit.replacement.len();
        let byte = if self.byte < start {
            self.byte
        } else if self.byte > end || (start != end && self.byte == end) {
            replacement_end + (self.byte - end)
        } else {
            match self.affinity {
                Affinity::Before => start,
                Affinity::After => replacement_end,
            }
        };
        Ok(Self { byte, ..self })
    }

    /// Snaps a UTF-8 character boundary to a grapheme boundary on its affinity side.
    pub fn snap_grapheme(self, source: &str) -> Result<Self, EditError> {
        self.validate(source)?;
        let mut cursor = GraphemeCursor::new(self.byte, source.len(), true);
        if cursor.is_boundary(source, 0).expect("complete source") {
            return Ok(self);
        }
        let boundary = match self.affinity {
            Affinity::Before => self.previous_grapheme(source)?,
            Affinity::After => self.next_grapheme(source)?,
        };
        Ok(Self {
            byte: boundary.byte,
            ..self
        })
    }

    /// Moves to the previous extended grapheme boundary or stays at the start.
    pub fn previous_grapheme(self, source: &str) -> Result<Self, EditError> {
        self.validate(source)?;
        let mut cursor = GraphemeCursor::new(self.byte, source.len(), true);
        let byte = cursor.prev_boundary(source, 0).expect("complete source");
        Ok(byte.map_or(self, |byte| Self::new(byte, Affinity::After)))
    }

    /// Moves to the next extended grapheme boundary or stays at the end.
    pub fn next_grapheme(self, source: &str) -> Result<Self, EditError> {
        self.validate(source)?;
        let mut cursor = GraphemeCursor::new(self.byte, source.len(), true);
        let byte = cursor.next_boundary(source, 0).expect("complete source");
        Ok(byte.map_or(self, |byte| Self::new(byte, Affinity::Before)))
    }

    fn validate(self, source: &str) -> Result<(), EditError> {
        SourceRange::new(self.byte, self.byte).validate(source)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: SourcePoint,
    pub head: SourcePoint,
}

impl Selection {
    pub fn range(self) -> SourceRange {
        SourceRange::new(
            self.anchor.byte.min(self.head.byte),
            self.anchor.byte.max(self.head.byte),
        )
    }

    pub fn map_edit(self, source: &str, edit: &SourceEdit) -> Result<Self, EditError> {
        Ok(Self {
            anchor: self.anchor.map_edit(source, edit)?,
            head: self.head.map_edit(source, edit)?,
        })
    }
}

/// A source slice displayed verbatim, such as text, an opaque region, or an opened formula.
/// Display offsets are UTF-8 byte offsets relative to this slice.
#[derive(Clone, Copy, Debug)]
pub struct TextProjection<'a> {
    source: &'a str,
    source_span: SourceRange,
}

impl<'a> TextProjection<'a> {
    pub fn new(source: &'a str, source_span: SourceRange) -> Result<Self, EditError> {
        source_span.validate(source)?;
        Ok(Self { source, source_span })
    }

    pub fn text(self) -> &'a str {
        self.source_span.slice(self.source).unwrap()
    }

    /// Maps a display byte offset to a document grapheme boundary.
    /// Affinity can move the result outside the slice when it cuts a grapheme.
    pub fn to_source(self, point: SourcePoint) -> Result<SourcePoint, EditError> {
        point.validate(self.text())?;
        SourcePoint::new(self.source_span.start + point.byte, point.affinity)
            .snap_grapheme(self.source)
    }

    /// Maps a source offset inside the slice to display coordinates.
    /// A source grapheme boundary beyond an edge projects to that edge.
    pub fn to_display(self, point: SourcePoint) -> Result<SourcePoint, EditError> {
        let SourceRange { start, end } = self.source_span;
        if !(start..=end).contains(&point.byte) {
            return Err(EditError::InvalidRange);
        }
        let byte = point.snap_grapheme(self.source)?.byte.clamp(start, end) - start;
        Ok(SourcePoint { byte, ..point })
    }
}

/// The two logical ends of a displayed math unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Start,
    End,
}

/// Boundaries used to select a closed formula or place the caret as it opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MathSpans {
    pub whole: SourceRange,
    pub body: SourceRange,
}

impl MathSpans {
    pub fn outside(self, side: Side) -> SourcePoint {
        match side {
            Side::Start => SourcePoint::new(self.whole.start, Affinity::Before),
            Side::End => SourcePoint::new(self.whole.end, Affinity::After),
        }
    }

    pub fn inside(self, side: Side) -> SourcePoint {
        match side {
            Side::Start => SourcePoint::new(self.body.start, Affinity::After),
            Side::End => SourcePoint::new(self.body.end, Affinity::Before),
        }
    }
}

impl Node {
    pub fn math_spans(&self) -> Option<MathSpans> {
        let NodeKind::Math(kind) = self.kind else {
            return None;
        };
        let width = kind.delimiter_len();
        let body = if let crate::MathKind::Environment { close, .. } = kind {
            let start = self.span.start.checked_add(width)?;
            let end = self.span.end.checked_sub(close)?;
            (start <= end).then_some(SourceRange::new(start, end))?
        } else {
            delimited_body(self.span, width)?
        };
        Some(MathSpans {
            whole: self.span,
            body,
        })
    }

    /// Whether a closed math node has no opaque syntax in its parsed body.
    pub fn math_has_supported_syntax(&self) -> bool {
        fn contains_opaque(node: &Node) -> bool {
            matches!(node.kind, NodeKind::Opaque(_)) || node.children.iter().any(contains_opaque)
        }

        matches!(self.kind, NodeKind::Math(_)) && !contains_opaque(self)
    }

    /// The mandatory title's source range, excluding its braces.
    pub fn heading_title(&self) -> Option<SourceRange> {
        if !matches!(self.kind, NodeKind::Heading(_)) {
            return None;
        }
        let title = self.children.last()?;
        if title.kind != NodeKind::Group {
            return None;
        }
        delimited_body(title.span, 1)
    }
}

fn delimited_body(span: SourceRange, width: usize) -> Option<SourceRange> {
    let start = span.start.checked_add(width)?;
    let end = span.end.checked_sub(width)?;
    (start <= end).then_some(SourceRange::new(start, end))
}
