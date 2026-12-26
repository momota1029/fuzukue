//! Shared by the Workbench editor and desk textareas. All coordinates refer
//! to the original UTF-8 source, including concealed syntax.
use std::rc::Rc;

use gpui_kit::{
    base::input::{SourceProjection, SourceSpan},
    component::ActiveTheme as _,
    px, App, Font, FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle,
    Window,
};

use super::{Markdown, Style};

pub(crate) fn markdown_projection(
    markdown: Markdown,
    code_font: Font,
    window: &Window,
    cx: &App,
) -> SourceProjection {
    let text_style = window.text_style();
    let size = text_style.font_size.to_pixels(window.rem_size());
    let theme = cx.theme();
    let spans = markdown
        .symbols
        .into_iter()
        .map(|symbol| {
            let text = if symbol.replacement.is_empty() {
                None
            } else {
                let len = symbol.replacement.len();
                Some(window.text_system().shape_line(
                    symbol.replacement.into(),
                    size,
                    &[text_style.to_run(len)],
                    None,
                ))
            };
            let width = text.as_ref().map_or(px(0.), |line| line.width);
            SourceSpan {
                range: symbol.range,
                reveal: symbol.reveal,
                size: gpui_kit::size(width, window.line_height()),
                inline: true,
                display: false,
                editor: None,
                paint: Rc::new(move |bounds, window, cx| {
                    if let Some(line) = &text {
                        let _ = line.paint(
                            bounds.origin,
                            bounds.size.height,
                            gpui_kit::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }),
            }
        })
        .collect();
    let font_scale = cx
        .try_global::<gpui_kit::base::text::CodeTypography>()
        .map_or(1., |code| code.size_scale);
    let mut fonts = Vec::new();
    let styles = markdown
        .styles
        .into_iter()
        .map(|(range, kind)| {
            let mut style = HighlightStyle::default();
            match kind {
                Style::Heading(1 | 2) => style.font_weight = Some(FontWeight::BOLD),
                Style::Heading(_) | Style::TableHeader => {
                    style.font_weight = Some(FontWeight::SEMIBOLD)
                }
                Style::Strong => style.font_weight = Some(FontWeight::BOLD),
                Style::Emphasis => style.font_style = Some(FontStyle::Italic),
                Style::Strike => {
                    style.strikethrough = Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    })
                }
                Style::InlineCode | Style::Code => {
                    style.background_color = Some(theme.muted);
                    fonts.push((range.clone(), code_font.clone()));
                }
                Style::Quote => style.color = Some(theme.muted_foreground),
                Style::Link | Style::Underline => {
                    if kind == Style::Link {
                        style.color = Some(theme.link);
                    }
                    style.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(theme.link),
                        wavy: false,
                    });
                }
            }
            (range, style)
        })
        .collect();
    let links = markdown
        .links
        .into_iter()
        .map(|(range, url)| (range, url.into()))
        .collect();
    SourceProjection {
        spans,
        inline_code: Vec::new(),
        inline_gaps: Vec::new(),
        styles,
        links,
        fonts,
        font_scale,
        indexed: false,
    }
}
