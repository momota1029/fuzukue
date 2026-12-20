//! Temporary paint over the last typeset page while the next one is pending.
//! The canvas contributes no hitbox. Selection remains owned by the sheet.
use std::sync::Arc;

use gpui_kit::{
    canvas, fill, font, point, rgb, size, App, Bounds, ContentMask, IntoElement, ObjectFit, Pixels,
    RenderImage, SharedString, Styled, TextAlign, TextRun, Window,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug)]
pub(super) enum Op {
    Clear(Rect),
    Copy {
        from: Rect,
        left: f32,
        top: f32,
    },
    Text {
        rect: Rect,
        text: String,
        // Font em and baseline below the top of the row, in page heights.
        em: f32,
        baseline: Option<f32>,
    },
}

pub(super) fn overlay(image: Arc<RenderImage>, ops: Vec<Op>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            if bounds.is_empty() || image.frame_count() == 0 {
                return;
            }
            let page = ObjectFit::Contain.get_bounds(bounds, image.size(0));
            window.with_content_mask(Some(ContentMask { bounds: page }), |window| {
                for op in ops {
                    match op {
                        Op::Clear(rect) => {
                            let area = rect.on(page);
                            if !area.is_empty() {
                                window.paint_quad(fill(area, rgb(0xffffff)));
                            }
                        }
                        Op::Copy { from, left, top } => {
                            let source = from.on(page);
                            let shift = point(
                                page.size.width * (left - from.left),
                                page.size.height * (top - from.top),
                            );
                            let dest = Bounds::new(source.origin + shift, source.size);
                            if dest.is_empty() {
                                continue;
                            }
                            // Translate the original texture and clip the destination.
                            // Cropping the atlas tile first would round its edges
                            // separately and rescale the copy at fractional zoom.
                            let moved = Bounds::new(page.origin + shift, page.size);
                            window.with_content_mask(
                                Some(ContentMask { bounds: dest }),
                                |window| {
                                    let _ = window.paint_image(
                                        moved,
                                        moved,
                                        Default::default(),
                                        image.clone(),
                                        0,
                                        false,
                                    );
                                },
                            );
                        }
                        Op::Text {
                            rect,
                            text,
                            em,
                            baseline,
                        } => paint_text(
                            rect.on(page),
                            text,
                            page.size.height * em,
                            baseline.map(|y| page.size.height * y),
                            window,
                            cx,
                        ),
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

impl Rect {
    fn on(self, page: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            page.origin + point(page.size.width * self.left, page.size.height * self.top),
            size(
                page.size.width * (self.right - self.left),
                page.size.height * (self.bottom - self.top),
            ),
        )
    }
}

fn family() -> &'static str {
    if cfg!(target_os = "windows") {
        "Yu Mincho"
    } else if cfg!(target_os = "macos") {
        "Hiragino Mincho ProN"
    } else {
        "DejaVu Serif"
    }
}

/// Cache printable ASCII widths once per editor. A fixed 0.57 em box would
/// force wide letters such as W and M to render at a much smaller size.
#[allow(dead_code)]
pub(super) fn ascii_advances(cx: &App) -> [f32; 128] {
    let system = cx.text_system();
    let face = system.resolve_font(&font(family()));
    let mut widths = [0.57; 128];
    for byte in b' '..=b'~' {
        if let Ok(size) = system.advance(face, gpui_kit::px(1.), char::from(byte)) {
            let advance = f32::from(size.width);
            if advance.is_finite() && advance > 0. {
                widths[byte as usize] = advance;
            }
        }
    }
    widths
}

fn paint_text(
    area: Bounds<Pixels>,
    text: String,
    em: Pixels,
    baseline: Option<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if area.is_empty() || text.is_empty() || text.contains(['\r', '\n']) {
        return;
    }
    let runs = [TextRun {
        len: text.len(),
        font: font(family()),
        color: rgb(0x000000).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let text = SharedString::from(text);
    let shape = |em| {
        window
            .text_system()
            .shape_line(text.clone(), em, &runs, None)
    };
    let mut line = shape(em);
    if line.width <= Pixels::ZERO || em <= Pixels::ZERO {
        return;
    }
    // Ascent + descent can exceed an em by a large margin, especially for
    // CJK fonts. That is line spacing, not a reason to shrink the glyphs.
    if line.width > area.size.width * 1.02 {
        line = shape(em * (area.size.width / line.width));
    }
    let mut origin = area.origin;
    if let Some(y) = baseline {
        // GPUI centers the line's ascent/descent in the requested height.
        origin.y += baseline_shift(y, area.size.height, line.ascent, line.descent);
    }
    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        let _ = line.paint(
            origin,
            area.size.height,
            TextAlign::Center,
            Some(area.size.width),
            window,
            cx,
        );
    });
}

fn baseline_shift(target: Pixels, height: Pixels, ascent: Pixels, descent: Pixels) -> Pixels {
    target - (height + ascent - descent) / 2.
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::px;

    #[test]
    fn aligns_different_font_metrics_to_the_same_paper_baseline() {
        for (up, down) in [(12., 4.), (18., 6.), (14., 4.)] {
            let shift = baseline_shift(px(14.), px(16.), px(up), px(down));
            let padding = (16. - up - down) / 2.;
            assert_eq!(shift + px(padding + up), px(14.));
        }
    }
}
