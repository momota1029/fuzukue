//! Experimental TeX-style layout with lossless source ownership.
//! Coordinates are em units, y down, relative to the root baseline.
//! Ranges always address the original, unexpanded, pre-edit UTF-8 source.
mod layout;
mod macros;
mod parser;
mod selection;
pub use layout::{
    BoxNode, FallbackMeasure, MeasureText, Primitive, Rect, TextMetrics, TextStyle, layout,
    layout_with,
};
pub use parser::{
    Accent, Class, Error, Kind, MatrixKind, Node, StyleMode, Variant, parse, parse_range,
    parse_range_with,
};
pub use parser::{document_node, parse_document_node, parse_document_node_with};
pub use selection::{Selection, source_caret_rect, source_selection_rects};
// Let source-backed hosts depend on one crate for parsing, editing, and layout.
pub use sudare_core as core;
pub use sudare_core::SourceRange;
