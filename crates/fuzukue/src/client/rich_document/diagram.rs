use super::{accent, attr, column, raw, Region, Viewer};
use fuzukue_rich_document::{chat::Diagram, Element, Part};
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    canvas,
    component::{
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        ActiveTheme as _, Sizable as _,
    },
    div, point,
    prelude::*,
    px, relative, rgb, App, Bounds, Context, Div, Hsla, MouseButton, PathBuilder, Pixels, Point,
    ScrollHandle, Window,
};

const NODE_WIDTH: f32 = 62.;
const NODE_HEIGHT: f32 = 32.;
const DOCUMENT_NODE_SIZE: [f32; 2] = [NODE_WIDTH, NODE_HEIGHT];
const CHAT_NODE_SIZE: [f32; 2] = [144., 46.];

pub(super) struct Drag {
    id: String,
    expected: String,
    bounds: Bounds<Pixels>,
    pointer: Point<Pixels>,
    start: [f32; 2],
    position: [f32; 2],
}

#[derive(Clone, Copy)]
struct Connection {
    from: [f32; 2],
    to: [f32; 2],
    dashes: Option<[Pixels; 2]>,
    active: bool,
    color: Hsla,
}

impl Viewer {
    pub(super) fn mechanism(&self, element: &Element, region: Region, cx: &Context<Self>) -> Div {
        let key = element.range.start;
        let theme = cx.theme();
        let nodes: Vec<_> = element
            .children
            .iter()
            .filter(|element| element.name == "node")
            .collect();
        let edges: Vec<_> = element
            .children
            .iter()
            .filter(|element| element.name == "edge")
            .collect();
        let rows = nodes.len().div_ceil(2).max(1);
        let height = (rows as f32 * 66. + 42.).max(130.);
        let positions: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let default = [
                    if nodes.len() == 1 {
                        0.5
                    } else if index % 2 == 0 {
                        0.26
                    } else {
                        0.74
                    },
                    (index / 2 + 1) as f32 / (rows + 1) as f32,
                ];
                if let Some(drag) = self
                    .drag
                    .as_ref()
                    .filter(|drag| node.id() == Some(&drag.id))
                {
                    drag.position
                } else {
                    [
                        coordinate(node, "x", default[0]),
                        coordinate(node, "y", default[1]),
                    ]
                }
            })
            .collect();
        let position = |id: &str| {
            nodes
                .iter()
                .position(|node| node.id() == Some(id))
                .map(|i| positions[i])
        };
        let figure = element.id().filter(|id| self.document.by_id(id).is_some());
        let highlighted: std::collections::HashSet<_> = self
            .document
            .elements()
            .into_iter()
            .filter(|focus| {
                figure.is_some()
                    && focus.name == "focus"
                    && self.focus.contains(&focus.range.start)
                    && attr(focus, "figure") == figure
            })
            .filter_map(|focus| attr(focus, "highlight"))
            .flat_map(str::split_whitespace)
            .collect();
        let active = |item: &Element| {
            item.id()
                .is_some_and(|id| highlighted.contains(id) || self.selected.as_deref() == Some(id))
        };
        let links: Vec<_> = edges
            .iter()
            .filter_map(|edge| {
                let from = position(attr(edge, "from")?)?;
                let to = position(attr(edge, "to")?)?;
                let evidence = attr(edge, "evidence").unwrap_or("unverified");
                Some((
                    Connection {
                        from,
                        to,
                        dashes: match evidence {
                            "supported" => None,
                            "unsupported" => Some([px(1.), px(3.)]),
                            _ => Some([px(4.), px(3.)]),
                        },
                        active: active(edge),
                        color: if evidence == "supported" {
                            theme.foreground
                        } else {
                            evidence_color(evidence, cx)
                        },
                    },
                    attr(edge, "source").map(str::to_owned),
                ))
            })
            .collect();
        let graphics = links.clone();
        let geometry = self.geometry.clone();
        let accent = accent(cx);
        let geometry_for_click = geometry.clone();
        let board = div()
            .relative()
            .h(px(height))
            .min_w_0()
            .border_1()
            .border_color(theme.border)
            .rounded_md()
            .bg(theme.background)
            .child(
                canvas(
                    move |bounds, _, _| {
                        geometry.borrow_mut().diagrams.insert(key, bounds);
                    },
                    move |bounds, _, window, _| {
                        for (edge, _) in graphics {
                            edge.paint(bounds, DOCUMENT_NODE_SIZE, accent, window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(nodes.iter().zip(&positions).map(|(node, position)| {
                let id = self.block_id(node);
                let selected = id.as_ref().is_some_and(|id| self.highlighted_nodes.contains(id));
                let active = selected || active(node) || self.reader_tag_highlighted(node);
                let label = attr(node, "label")
                    .or(node.id())
                    .unwrap_or("Node")
                    .to_owned();
                let raw = node.raw(&self.document.source).to_owned();
                let position = *position;
                let marker = node_box(
                    position,
                    DOCUMENT_NODE_SIZE,
                    if active { accent } else { theme.border },
                    if active { accent.opacity(0.12) } else { theme.background },
                )
                    .id(format!("node-{}", node.id().unwrap_or_default()));
                if self.reading_only() {
                    if let Some(id) = id {
                        return marker.child(
                            Button::new(format!("diagram-highlight-{id}"))
                                .accessibility_label(label.clone())
                                .label(if active { format!("✓ {label}") } else { label })
                                .small()
                                .ghost()
                                .size_full()
                                .selected(active)
                                .toggled(selected)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.highlighted_nodes.remove(&id) {
                                        this.highlighted_nodes.insert(id.clone());
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        );
                    }
                    return marker.child(label);
                }
                marker
                    .child(label)
                    .when_some(id, |node, id| {
                        node.cursor_move().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, cx| {
                                if this.saving() {
                                    return;
                                }
                                let bounds = this.geometry.borrow().diagrams.get(&key).copied();
                                if let Some(bounds) = bounds {
                                    this.drag = Some(Drag {
                                        id: id.clone(),
                                        expected: raw.clone(),
                                        bounds,
                                        pointer: event.position,
                                        start: position,
                                        position,
                                    });
                                    cx.stop_propagation();
                                }
                            }),
                        )
                    })
            }))
            .id(format!("diagram-{key}"))
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                    let bounds = geometry_for_click.borrow().diagrams.get(&key).copied();
                    if let Some(bounds) = bounds {
                        if let Some((_, Some(id))) = links.iter().find(|(edge, source)| {
                            source.is_some() && edge.hit(bounds, event.position())
                        }) {
                            this.jump(id, Some(key), window, cx);
                        }
                    }
                }),
            );

        let edge_rows = edges.into_iter().map(|edge| {
            let id = edge.id().unwrap_or("edge");
            let evidence = attr(edge, "evidence").unwrap_or("unverified");
            let kind = match attr(edge, "kind") {
                Some("bind") => "Binding",
                Some(kind) => kind,
                None => self.locale().text("editor-connection"),
            };
            let label = match evidence {
                "supported" => self.locale().text("editor-supported"),
                "unsupported" => self.locale().text("editor-unsupported"),
                _ => self.locale().text("editor-unverified"),
            };
            let active = active(edge);
            let label_color = if evidence == "supported" {
                theme.muted_foreground
            } else {
                evidence_color(evidence, cx)
            };
            let row = div()
                .flex()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if active { accent } else { theme.border })
                .bg(if active {
                    accent.opacity(0.09)
                } else {
                    theme.background
                })
                .child(div().text_xs().child(kind.to_owned()))
                .child(div().text_xs().text_color(label_color).child(label));
            if let Some(source) = attr(edge, "source") {
                let source = source.to_owned();
                row.child(
                    Button::new(format!("edge-{id}"))
                        .label(self.locale().text("editor-source"))
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.jump(&source, Some(key), window, cx)
                        })),
                )
            } else {
                row
            }
        });
        let other_content = self.document.parts(element.content_range.clone(), &element.children).into_iter()
            .filter(|part| !matches!(part, Part::Element(item) if matches!(item.name.as_str(), "node" | "edge")))
            .filter_map(|part| self.part(part, region, Some(key), cx));
        let malformed = element
            .children
            .iter()
            .filter(|item| match item.name.as_str() {
                "node" => {
                    item.id().is_none() || !item.content(&self.document.source).trim().is_empty()
                }
                "edge" => {
                    item.id().is_none()
                        || !item.content(&self.document.source).trim().is_empty()
                        || attr(item, "from").and_then(position).is_none()
                        || attr(item, "to").and_then(position).is_none()
                }
                _ => false,
            })
            .map(|item| raw(item.raw(&self.document.source), cx));
        column()
            .gap_2()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .child(
                div()
                    .font_semibold()
                    .px_1()
                    .child(attr(element, "title").unwrap_or("Mechanism").to_owned()),
            )
            .child(board)
            .children(edge_rows)
            .children(other_content)
            .children(malformed)
    }

    pub(super) fn drag_node(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        let delta = position - drag.pointer;
        let axis = |start: f32, delta: Pixels, size: Pixels, margin: f32| {
            let size = f32::from(size).max(1.);
            let margin = (margin / size).min(0.49);
            (start + f32::from(delta) / size).clamp(margin, 1. - margin)
        };
        let position = [
            axis(
                drag.start[0],
                delta.x,
                drag.bounds.size.width,
                NODE_WIDTH / 2.,
            ),
            axis(
                drag.start[1],
                delta.y,
                drag.bounds.size.height,
                NODE_HEIGHT / 2.,
            ),
        ];
        if delta.x.abs() + delta.y.abs() > px(3.) || drag.start != drag.position {
            drag.position = position;
            cx.notify();
        }
    }

    pub(super) fn finish_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if drag.start == drag.position {
            self.apply_latest_if_clean(window, cx);
        } else {
            let [x, y] = drag.position;
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            if self.remote.is_none() {
                let result = self.save_fixture(|document| document.move_node(&drag.id, &drag.expected, x, y));
                self.notice = Some(match result {
                    Ok(()) => format!("Saved position for #{}", drag.id),
                    Err(error) => error.to_string(),
                });
                cx.notify();
                return;
            }
            match self.document.move_node(&drag.id, &drag.expected, x, y) {
                Ok(text) => {
                    self.apply_source(text.clone());
                    self.save_text(text, super::remote::Save::Position, window, cx);
                }
                Err(error) => self.notice = Some(error),
            }
            cx.notify();
        }
    }
}

pub(crate) fn chat_diagram(diagram: Diagram, key: String, window: &mut Window, cx: &mut App) -> Div {
    let scroll = window
        .use_keyed_state(format!("{key}-diagram-scroll"), cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let theme = cx.theme();
    let Diagram { title, labels, edges, layers } = diagram;
    let [node_width, node_height] = CHAT_NODE_SIZE;
    let horizontal_step = node_width + 40.;
    let vertical_step = node_height + 36.;
    let padding = 18.;
    let columns = layers.iter().map(Vec::len).max().unwrap_or(1);
    let width = node_width + (columns - 1) as f32 * horizontal_step + 2. * padding;
    let height = node_height + (layers.len() - 1) as f32 * vertical_step + 2. * padding;
    let mut positions = vec![[0., 0.]; labels.len()];
    for (row, layer) in layers.iter().enumerate() {
        let center = (layer.len() - 1) as f32 / 2.;
        for (column, &node) in layer.iter().enumerate() {
            positions[node] = [
                0.5 + (column as f32 - center) * horizontal_step / width,
                (padding + node_height / 2. + row as f32 * vertical_step) / height,
            ];
        }
    }
    let links: Vec<_> = edges
        .into_iter()
        .map(|(from, to)| Connection {
            from: positions[from],
            to: positions[to],
            dashes: None,
            active: false,
            color: theme.foreground,
        })
        .collect();
    let board = div()
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    for edge in &links {
                        edge.paint(bounds, CHAT_NODE_SIZE, edge.color, window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .children(labels.into_iter().zip(positions).map(|(label, position)| {
            node_box(position, CHAT_NODE_SIZE, theme.border, theme.background).child(
                div()
                    .min_w_0()
                    .px_2()
                    .text_center()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(label),
            )
        }));
    column()
        .my_2()
        .gap_1()
        .p_2()
        .min_w_0()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted)
        .children(title.map(|title| div().px_1().font_semibold().child(title)))
        .child(
            div()
                .id(format!("{key}-diagram"))
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&scroll)
                .child(div().w_full().min_w(px(width)).flex().justify_center().child(board))
                .horizontal_scrollbar(&scroll),
        )
}

fn node_box([x, y]: [f32; 2], [w, h]: [f32; 2], border: Hsla, background: Hsla) -> Div {
    div()
        .absolute()
        .left(relative(x))
        .top(relative(y))
        .ml(px(-w / 2.))
        .mt(px(-h / 2.))
        .w(px(w))
        .h(px(h))
        .border_1()
        .rounded_md()
        .border_color(border)
        .bg(background)
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .overflow_hidden()
}

fn coordinate(node: &Element, name: &str, default: f32) -> f32 {
    attr(node, name)
        .and_then(|value| value.parse().ok())
        .filter(|value| (0.0..=1.0).contains(value))
        .unwrap_or(default)
}

pub(super) fn evidence_color(evidence: &str, cx: &gpui_kit::App) -> Hsla {
    rgb(match (evidence, cx.theme().is_dark()) {
        ("unsupported", true) => 0xff9da5,
        ("unsupported", false) => 0xb62738,
        (_, true) => 0xffb672,
        (_, false) => 0x94510a,
    })
    .into()
}

impl Connection {
    fn segment(
        self,
        bounds: Bounds<Pixels>,
        [width, height]: [f32; 2],
    ) -> (Point<Pixels>, Point<Pixels>) {
        let at =
            |[x, y]: [f32; 2]| bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
        let start = at(self.from);
        let end = at(self.to);
        let delta = end - start;
        // Stop each end at the edge of its rectangular node.
        let inset = ((width / 2. + 2.) / f32::from(delta.x).abs())
            .min((height / 2. + 2.) / f32::from(delta.y).abs())
            .min(0.5);
        (start + delta * inset, end - delta * inset)
    }

    fn hit(self, bounds: Bounds<Pixels>, pointer: Point<Pixels>) -> bool {
        let (start, end) = self.segment(bounds, DOCUMENT_NODE_SIZE);
        let delta = end - start;
        let x = f32::from(delta.x);
        let y = f32::from(delta.y);
        let length = x * x + y * y;
        if length <= 0. {
            return false;
        }
        let relative = pointer - start;
        let t = (f32::from(relative.x) * x + f32::from(relative.y) * y) / length;
        let error = relative - delta * t;
        (0. ..=1.).contains(&t) && f32::from(error.x).hypot(f32::from(error.y)) < 9.
    }

    fn paint(self, bounds: Bounds<Pixels>, node_size: [f32; 2], accent: Hsla, window: &mut Window) {
        let (start, end) = self.segment(bounds, node_size);
        let delta = end - start;
        let length = f32::from(delta.x).hypot(f32::from(delta.y));
        if length <= 1. {
            return;
        }
        let direction = delta * (1. / length);
        let normal = point(-direction.y, direction.x);
        let mut path = PathBuilder::stroke(px(if self.active { 3. } else { 1.5 }));
        if let Some(dashes) = self.dashes {
            path = path.dash_array(&dashes);
        }
        path.move_to(start);
        path.line_to(end);
        if let Ok(path) = path.build() {
            window.paint_path(path, if self.active { accent } else { self.color });
        }
        let mut arrow = PathBuilder::fill();
        arrow.move_to(end);
        arrow.line_to(end - direction * 7. + normal * 3.5);
        arrow.line_to(end - direction * 7. - normal * 3.5);
        arrow.close();
        if let Ok(path) = arrow.build() {
            window.paint_path(path, if self.active { accent } else { self.color });
        }
    }
}
