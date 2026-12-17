use gpui_kit::{Rgba, rgb};
use sudare_core::{Affinity, Node, NodeKind, SourcePoint};

use crate::projection::contains;

/// Optional caret colors for mixed-view editing contexts. Missing colors use [Theme::cursor].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CursorColors {
    pub prose: Option<Rgba>,
    pub formula_source: Option<Rgba>,
    pub heading_source: Option<Rgba>,
}

/// Colors supplied by the host for a SudaRe view. Alpha is supported by GPUI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub background: Rgba,
    pub text: Rgba,
    pub muted_text: Rgba,
    pub heading: Rgba,
    pub formula_ink: Rgba,
    pub source_background: Rgba,
    pub source_text: Rgba,
    pub selection: Rgba,
    pub cursor: Rgba,
    /// Mixed-view caret overrides. Full-source view uses `cursor`.
    pub cursor_colors: CursorColors,
    pub ime_underline: Rgba,
    pub preview_background: Rgba,
    pub preview_text: Rgba,
    /// Divider above the formula preview.
    pub border: Rgba,
}

impl Theme {
    /// The original light palette, also used by [Default].
    pub fn light() -> Self {
        Self {
            background: rgb(0xfffcf6),
            text: rgb(0x222d3a),
            muted_text: rgb(0x496b5b),
            heading: rgb(0x17324f),
            formula_ink: rgb(0x243952),
            source_background: rgb(0xf5f0e8),
            source_text: rgb(0x79401b),
            selection: rgb(0xd3e6fb),
            cursor: rgb(0x1b548d),
            cursor_colors: CursorColors::default(),
            ime_underline: rgb(0x1b548d),
            preview_background: rgb(0xf5f0e8),
            preview_text: rgb(0x79401b),
            border: rgb(0xe4dbd0),
        }
    }

    /// A dark palette for reading and editing LaTeX.
    pub fn dark() -> Self {
        Self {
            background: rgb(0x181e27),
            text: rgb(0xe3eaf2),
            muted_text: rgb(0x9dc8b4),
            heading: rgb(0xc5dcfb),
            formula_ink: rgb(0xd6e7ff),
            source_background: rgb(0x2c2a2d),
            source_text: rgb(0xffd09f),
            selection: rgb(0x364c68),
            cursor: rgb(0x8ec5ff),
            cursor_colors: CursorColors::default(),
            ime_underline: rgb(0x8ec5ff),
            preview_background: rgb(0x242d3a),
            preview_text: rgb(0xffd09f),
            border: rgb(0x64748b),
        }
    }
    pub(crate) fn mixed_cursor(&self, nodes: &[Node], at: SourcePoint) -> Rgba {
        let colors = self.cursor_colors;
        if colors == CursorColors::default() {
            return self.cursor;
        }
        let index = nodes.partition_point(|node| {
            node.span.end < at.byte || node.span.end == at.byte && at.affinity == Affinity::After
        });
        let kind = nodes.get(index)
            .filter(|node| contains(node.span, at))
            .map(|node| node.kind);
        match kind {
            Some(NodeKind::Math(_)) => colors.formula_source,
            Some(NodeKind::Heading(_)) => colors.heading_source,
            None | Some(NodeKind::Text | NodeKind::Trivia) => colors.prose,
            _ => None,
        }.unwrap_or(self.cursor)
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Relative luminance of opaque sRGB colors.
    fn luminance(color: Rgba) -> f32 {
        fn linear(channel: f32) -> f32 {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn contrast(foreground: Rgba, background: Rgba) -> f32 {
        let a = luminance(foreground);
        let b = luminance(background);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn caret_overrides_follow_the_source_context_and_affinity() {
        let source = "\\section{Title} prose $x$";
        let snapshot = sudare_core::Snapshot::parse(source.into());
        let base = Theme::light();
        let prose = rgb(0x112233);
        let formula = rgb(0x445566);
        let heading = rgb(0x778899);
        let mut theme = Theme {
            cursor_colors: CursorColors {
                prose: Some(prose),
                formula_source: Some(formula),
                heading_source: Some(heading),
            },
            ..base
        };
        let color_at = |palette: &Theme, byte, affinity| {
            palette.mixed_cursor(snapshot.nodes(), SourcePoint::new(byte, affinity))
        };
        let math_start = source.find('$').unwrap();
        assert_eq!(color_at(&theme, 0, Affinity::After), heading);
        assert_eq!(color_at(&theme, math_start, Affinity::Before), prose);
        assert_eq!(color_at(&theme, math_start, Affinity::After), formula);
        theme.cursor_colors.formula_source = None;
        assert_eq!(color_at(&theme, math_start + 1, Affinity::After), base.cursor);
    }

    #[test]
    fn built_in_palettes_keep_text_and_formulas_legible() {
        const MIN_TEXT_CONTRAST: f32 = 4.5;
        for (name, theme) in [("light", Theme::light()), ("dark", Theme::dark())] {
            assert_ne!(theme.muted_text, theme.text, "{name} comments and prose");
            for (surface, ink, background) in [
                ("prose", theme.text, theme.background),
                ("muted text", theme.muted_text, theme.background),
                ("heading", theme.heading, theme.background),
                ("formula", theme.formula_ink, theme.background),
                ("opened source", theme.source_text, theme.source_background),
                ("preview label", theme.preview_text, theme.preview_background),
                ("preview formula", theme.formula_ink, theme.preview_background),
                ("selected prose", theme.text, theme.selection),
                ("selected comment", theme.muted_text, theme.selection),
                ("selected heading", theme.heading, theme.selection),
                ("selected formula", theme.formula_ink, theme.selection),
                ("selected source", theme.source_text, theme.selection),
            ] {
                let ratio = contrast(ink, background);
                assert!(ratio >= MIN_TEXT_CONTRAST, "{name} {surface}: {ratio:.2}:1");
            }
        }
    }
}
