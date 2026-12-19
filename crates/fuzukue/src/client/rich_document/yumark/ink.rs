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
    Copy { from: Rect, left: f32, top: f32 },
    Text { rect: Rect, text: String },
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
                        Op::Text { rect, text } => paint_text(rect.on(page), text, window, cx),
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

fn paint_text(area: Bounds<Pixels>, text: String, window: &mut Window, cx: &mut App) {
    if area.is_empty() || text.is_empty() || text.contains(['\r', '\n']) {
        return;
    }
    let family = if cfg!(target_os = "windows") {
        "Yu Mincho"
    } else if cfg!(target_os = "macos") {
        "Hiragino Mincho ProN"
    } else {
        "DejaVu Serif"
    };
    let runs = [TextRun {
        len: text.len(),
        font: font(family),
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
    let mut line = shape(area.size.height);
    let h = line.ascent + line.descent;
    if line.width <= Pixels::ZERO || h <= Pixels::ZERO {
        return;
    }
    let fit = (area.size.width / line.width).min(area.size.height / h);
    if fit < 1. {
        line = shape(area.size.height * fit);
    }
    window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
        let _ = line.paint(
            area.origin,
            area.size.height,
            TextAlign::Center,
            Some(area.size.width),
            window,
            cx,
        );
    });
}
