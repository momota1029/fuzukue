//! A scrollable board for the same read-only mechanism blocks as the
//! desktop reader. The common parser supplies graph layout and source spans.

use fuzukue_rich_document::chat::Diagram;
use gpui_kit::{
    base::StyledExt as _,
    canvas,
    component::{scroll::ScrollableElement as _, v_flex, ActiveTheme as _},
    div, point,
    prelude::*,
    px, App, Div, Hsla, PathBuilder, Pixels, Point, ScrollHandle, Window,
};

const W: f32 = 104.;
const H: f32 = 48.;

pub(super) fn draw(graph: &Diagram, key: &str, window: &mut Window, cx: &mut App) -> Div {
    let scroll = window
        .use_keyed_state(format!("{key}-scroll"), cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let theme = cx.theme();
    let columns = graph.layers.iter().map(Vec::len).max().unwrap_or(1);
    let width = columns as f32 * (W + 20.);
    let height = graph.layers.len() as f32 * (H + 28.);
    let mut centers = vec![point(px(0.), px(0.)); graph.labels.len()];
    for (row, layer) in graph.layers.iter().enumerate() {
        let left = (width - layer.len() as f32 * (W + 20.)) / 2.;
        for (column, &index) in layer.iter().enumerate() {
            centers[index] = point(
                px(left + (column as f32 + 0.5) * (W + 20.)),
                px((row as f32 + 0.5) * (H + 28.)),
            );
        }
    }
    let links: Vec<_> = graph
        .edges
        .iter()
        .map(|&(a, b)| (centers[a], centers[b]))
        .collect();
    let color = theme.foreground;
    let board = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for &(start, end) in &links {
                        arrow(bounds.origin + start, bounds.origin + end, color, window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .children(graph.labels.iter().zip(centers).map(|(label, pos)| {
            div()
                .absolute()
                .left(pos.x - px(W / 2.))
                .top(pos.y - px(H / 2.))
                .flex()
                .items_center()
                .justify_center()
                .w(px(W))
                .h(px(H))
                .border_1()
                .border_color(theme.border)
                .rounded_md()
                .bg(theme.background)
                .overflow_hidden()
                .child(
                    div()
                        .min_w_0()
                        .px_1()
                        .text_sm()
                        .text_center()
                        .whitespace_normal()
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(label.clone()),
                )
        }));
    v_flex()
        .my_2()
        .gap_1()
        .min_w_0()
        .w_full()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .children(
            graph
                .title
                .as_ref()
                .map(|title| div().px_2().pt_2().font_semibold().child(title.clone())),
        )
        .child(
            div()
                .id(key.to_owned())
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&scroll)
                .child(
                    div()
                        .w_full()
                        .min_w(px(width))
                        .flex()
                        .justify_center()
                        .child(board),
                )
                .horizontal_scrollbar(&scroll),
        )
}

fn arrow(start: Point<Pixels>, end: Point<Pixels>, color: Hsla, window: &mut Window) {
    let delta = end - start;
    let x = f32::from(delta.x);
    let y = f32::from(delta.y);
    let inset = ((W / 2. + 2.) / x.abs()).min((H / 2. + 2.) / y.abs());
    let direction = delta * (1. / x.hypot(y));
    let normal = point(-direction.y, direction.x);
    let tip = end - delta * inset;
    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(start + delta * inset);
    line.line_to(tip);
    if let Ok(path) = line.build() {
        window.paint_path(path, color);
    }
    let mut head = PathBuilder::fill();
    head.move_to(tip);
    head.line_to(tip - direction * 7. + normal * 3.5);
    head.line_to(tip - direction * 7. - normal * 3.5);
    head.close();
    if let Ok(path) = head.build() {
        window.paint_path(path, color);
    }
}
