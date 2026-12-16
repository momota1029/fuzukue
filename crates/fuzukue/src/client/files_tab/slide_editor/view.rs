use super::*;
use fuzukue_reading::deck::Alignment;
use fuzukue_reading::deck::Item;
use gpui_kit::{
    canvas,
    component::{v_flex, ActiveTheme as _},
    img, point, rgb, AnyElement, ClickEvent, FontWeight, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder,
};
const BLUE: u32 = 0x2563eb;
fn paint(value: &str) -> Hsla {
    rgb(u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(0)).into()
}
pub(super) fn scale([w, h]: [f32; 2]) -> f32 {
    ((w - 28.) / 960.).min((h - 28.) / 540.).clamp(0.05, 3.)
}
// Screen coordinates increase downwards, so positive angles rotate clockwise.
pub(super) fn arrow_points(w: f64, h: f64, degrees: f64) -> [(f64, f64); 7] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [(0., 0.28), (0.72, 0.28), (0.72, 0.), (1., 0.5),
     (0.72, 1.), (0.72, 0.72), (0., 0.72)].map(|(x, y)| {
        let (x, y) = ((x - 0.5) * w, (y - 0.5) * h);
        (x * cos - y * sin, x * sin + y * cos)
    })
}
fn short(s: &str) -> String {
    s.chars().take(72).collect()
}

#[derive(Clone, Copy)]
enum Tool {
    Change(Action),
    Edit(Field),
    Apply,
    Cancel,
    Back,
    Inspector,
    Image,
    Replace,
    Save(Format, bool),
    Open,
    Layer(usize),
}

impl Workspace {
    fn run(&mut self, tool: Tool, w: &mut Window, cx: &mut Context<Self>) {
        use Tool::*;
        if self.busy {
            return;
        }
        self.notice = None;
        cx.notify();
        if matches!(tool, Back) {
            self.exit(w, cx);
            return;
        }
        if matches!(tool, Cancel) {
            if self
                .field
                .as_ref()
                .is_none_or(|(_, i)| !crate::composing(i, w, cx))
            {
                self.field = None;
                self.focus.focus(w, cx);
            }
            return;
        }
        if let Err(e) = self.finish(w, cx) {
            self.fail(e, cx);
            return;
        }
        self.focus.focus(w, cx);
        match tool {
            Change(action) => {
                if let Err(e) = self.action(action, w, cx) {
                    self.fail(e, cx)
                }
            }
            Inspector => self.panel = !self.panel,
            Image | Replace => self.image(matches!(tool, Replace), cx),
            Save(format, copy) => self.save(format, copy, cx),
            Edit(field) => {
                if field == Field::Text && self.width < 640. {
                    self.panel = false
                }
                self.start(field, w, cx)
            }
            Open => {
                if let Some(i) = self.model.first() {
                    if let Ok(url) = url::Url::parse(&i.link) {
                        if matches!(url.scheme(), "http" | "https") && url.has_host() {
                            cx.open_url(url.as_str())
                        }
                    }
                }
            }
            Layer(index) => {
                self.model.selected.clear();
                self.model.select(index, false);
            }
            _ => {}
        }
    }
    fn button(
        &self,
        name: &str,
        label: impl Into<String>,
        tool: Tool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = label.into();
        let primary = matches!(tool, Tool::Save(Format::Json, false) | Tool::Apply);
        let hover = if primary {
            rgb(0x1d4ed8).into()
        } else {
            cx.theme().accent
        };
        let color = match tool {
            Tool::Change(Action::Ink(c) | Action::Fill(c)) if c != "none" => Some(paint(c)),
            _ => None,
        };
        h_flex()
            .id(format!("slides-{name}"))
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex_none()
            .min_h(px(30.))
            .min_w(px(28.))
            .px_2()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .hover(move |style| style.bg(hover))
            .when(primary, |b| b.bg(rgb(BLUE)).text_color(rgb(0xffffff)))
            .when(
                self.model.first().is_some_and(|item| match tool {
                    Tool::Change(Action::Bold) => item.bold,
                    Tool::Change(Action::Justify(value)) => item.align == value,
                    Tool::Change(Action::Ink(value)) => item.color.eq_ignore_ascii_case(value),
                    Tool::Change(Action::Fill(value)) => item.fill.eq_ignore_ascii_case(value),
                    _ => false,
                }),
                |b| b.border_1().border_color(rgb(BLUE)).bg(cx.theme().accent),
            )
            .when_some(color, |b, c| b.text_color(c).bg(rgb(0xcbd5e1)).text_lg())
            .child(label)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.standard_click() {
                    this.run(tool, window, cx)
                }
            }))
            .into_any_element()
    }
    fn tool(&self, name: &str, tool: Tool, cx: &Context<Self>) -> AnyElement {
        self.button(name, self.label(name), tool, cx)
    }
    fn measure(&self, stage: bool, cx: &Context<Self>) -> impl IntoElement {
        let weak = cx.weak_entity();
        let old = if stage { self.area } else { [self.width, 0.] };
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let next = [
                    f32::from(bounds.size.width),
                    if stage {
                        f32::from(bounds.size.height)
                    } else {
                        0.
                    },
                ];
                if next != old {
                    window.on_next_frame(move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if stage {
                                this.area = next
                            } else {
                                this.width = next[0]
                            }
                            cx.notify();
                        });
                    });
                }
            },
        )
        .absolute()
        .size_full()
    }
    fn ribbon(&self, cx: &Context<Self>) -> AnyElement {
        use Action::*;
        use Tool::*;
        let row = |id: &'static str| {
            h_flex()
                .id(id)
                .w_full()
                .flex_none()
                .overflow_x_scroll()
                .gap_1()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
        };
        let dirty = self.model.dirty || self.field.is_some();
        let header = row("slides-header")
            .child(self.button("back", format!("‹ {}", self.label("back")), Back, cx))
            .child(self.tool("save", Save(Format::Json, false), cx))
            .when(self.field.is_some(), |row| {
                row.child(self.tool("apply", Apply, cx))
                    .child(self.tool("cancel", Cancel, cx))
            })
            .child(
                div()
                    .text_xs()
                    .flex_none()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.label(if dirty { "draft" } else { "saved" })),
            )
            .child(self.tool("copy", Save(Format::Json, true), cx))
            .child(self.tool("undo", Change(Undo), cx))
            .child(self.tool("redo", Change(Redo), cx))
            .child(div().flex_1())
            .child(self.button("pdf", "PDF", Save(Format::Pdf, true), cx))
            .child(self.button("pptx", "PPTX", Save(Format::Pptx, true), cx))
            .child(self.button("beamer", "Beamer", Save(Format::Beamer, true), cx));
        let tools = row("slides-tools")
            .when(self.width < 900., |r| {
                r.child(self.tool("inspector", Inspector, cx))
            })
            .child(self.tool("add", Change(Add), cx))
            .child(self.tool("text", Change(Insert("text")), cx))
            .child(self.tool("image", Image, cx))
            .children(
                ["rect", "highlight", "note", "arrow", "math"]
                    .into_iter()
                    .map(|kind| self.tool(kind, Change(Insert(kind)), cx)),
            );
        v_flex()
            .flex_none()
            .w_full()
            .child(header)
            .child(tools)
            .when(self.busy || self.notice.is_some(), |v| {
                v.child(
                    div()
                        .id("slides-status")
                        .overflow_y_scroll()
                        .max_h(px(78.))
                        .px_3()
                        .py_1()
                        .bg(cx.theme().accent)
                        .text_sm()
                        .child(if self.busy {
                            self.label("loading").to_string()
                        } else {
                            self.notice.clone().unwrap_or_default()
                        }),
                )
            })
            .into_any_element()
    }

    fn rail(&self, compact: bool, cx: &Context<Self>) -> AnyElement {
        let list = if compact {
            h_flex().id("slides-rail").w_full().overflow_x_scroll()
        } else {
            v_flex()
                .id("slides-rail")
                .h_full()
                .w(px(144.))
                .overflow_y_scroll()
        };
        list.flex_none()
            .gap_2()
            .p_2()
            .children(self.model.deck().slides.iter().enumerate().map(|(n, s)| {
                let title = if s.title.is_empty() {
                    s.items
                        .iter()
                        .find(|i| !i.text.is_empty())
                        .map(|i| short(&i.text))
                        .unwrap_or_default()
                } else {
                    short(&s.title)
                };
                v_flex()
                    .id(format!("slides-page-{n}"))
                    .cursor_pointer()
                    .flex_none()
                    .rounded_md()
                    .p_1()
                    .gap_1()
                    .border_1()
                    .border_color(cx.theme().border)
                    .when(n == self.model.page, |v| {
                        v.bg(cx.theme().accent).border_color(rgb(BLUE))
                    })
                    .when(!compact, |v| {
                        v.child(
                            div()
                                .relative()
                                .overflow_hidden()
                                .w(px(112.))
                                .h(px(63.))
                                .bg(paint(&s.background))
                                .children(s.items.iter().take(100).map(|i| {
                                    let factor = 112. / 960.;
                                    div()
                                        .absolute()
                                        .left(px(i.x as f32 * factor))
                                        .top(px(i.y as f32 * factor))
                                        .w(px(i.w as f32 * factor))
                                        .h(px(i.h as f32 * factor))
                                        .child(self.content(i, i.w, i.h, factor))
                                })),
                        )
                    })
                    .child(
                        div()
                            .truncate()
                            .max_w(px(112.))
                            .text_xs()
                            .child(format!("{:02}  {title}", n + 1)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(Tool::Change(Action::Go(n)), window, cx)
                    }))
            }))
            .into_any_element()
    }

    fn field_view(&self, field: Field, cx: &Context<Self>) -> AnyElement {
        let key = field.key();
        let label = self.label(key);
        if let Some((_, input)) = self.field.as_ref().filter(|(active, _)| *active == field) {
            return div()
                .w_full()
                .min_w_0()
                .bg(cx.theme().background)
                .border_1()
                .rounded_md()
                .border_color(rgb(BLUE))
                .child(crate::chat_ui::composer_textarea(input, label))
                .into_any_element();
        }
        v_flex()
            .id(format!("slides-edit-{key}"))
            .w_full()
            .min_w_0()
            .cursor_pointer()
            .p_2()
            .gap_1()
            .bg(cx.theme().muted)
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .hover(|s| s.border_color(rgb(BLUE)))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_sm()
                    .child(short(self.model.value(field))),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.run(Tool::Edit(field), window, cx)),
            )
            .into_any_element()
    }
    fn inspector(&self, cx: &Context<Self>) -> AnyElement {
        use Action::*;
        use Tool::*;
        let row = || h_flex().flex_wrap().gap_1().w_full();
        let control = |key, action| self.tool(key, Change(action), cx);
        let caption = |key| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(self.label(key))
        };
        let mut pane = v_flex()
            .id("slides-properties")
            .h_full()
            .w(px(236.))
            .flex_none()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(cx.theme().border)
            .p_2()
            .gap_2();
        if let Some(i) = self.model.first() {
            pane = pane
                .child(caption("selection"))
                .child(div().text_sm().child(format!(
                    "{} × {}   ·   {:.0}, {:.0}   ·   {:.0} × {:.0}",
                    self.model.selected.len(),
                    self.label(&i.kind),
                    i.x,
                    i.y,
                    i.w,
                    i.h
                )))
                .child(
                    row()
                        .child(control("front", Front))
                        .child(control("delete", Delete)),
                );
            if self.model.selected.len() > 1 || !i.group.is_empty() {
                pane = pane
                    .child(
                        row()
                            .child(control("group", Group(true)))
                            .child(control("ungroup", Group(false))),
                    )
                    .child(
                        row().children(
                            [
                                ("left", Alignment::Left),
                                ("center", Alignment::Center),
                                ("right", Alignment::Right),
                                ("top", Alignment::Top),
                                ("middle", Alignment::Middle),
                                ("bottom", Alignment::Bottom),
                            ]
                            .into_iter()
                            .map(|(k, a)| control(k, Align(a))),
                        ),
                    );
            }
            if i.kind == "arrow" {
                pane = pane.child(control("rotate-arrow", RotateArrow));
            }
            if i.kind == "image" {
                pane = pane
                    .child(self.tool("replace", Replace, cx))
                    .child(caption("crop"))
                    .child(
                        row()
                            .children(
                                ["left", "top", "right", "bottom"]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(n, k)| {
                                        self.button(
                                            &format!("crop-{k}"),
                                            self.label(k),
                                            Change(Crop(Some(n))),
                                            cx,
                                        )
                                    }),
                            )
                            .child(control("reset", Crop(None))),
                    );
            } else {
                pane = pane
                    .child(
                        row()
                            .child(self.button("smaller", "A−", Change(Size(-2.)), cx))
                            .child(format!("{:.0} pt", i.font_size))
                            .child(self.button("larger", "A+", Change(Size(2.)), cx))
                            .child(control("bold", Bold)),
                    )
                    .child(
                        row().children(["left", "center", "right"].into_iter().map(|k| {
                            self.button(&format!("text-{k}"), self.label(k), Change(Justify(k)), cx)
                        })),
                    )
                    .child(self.tool("edit", Edit(Field::Text), cx));
                for fill in [false, true] {
                    let key = if fill { "fill" } else { "ink" };
                    pane = pane.child(caption(key)).child(
                        row().children(
                            [
                                "#152C47", "#2563EB", "#0D9488", "#DC2626", "#FACC15", "#FFFFFF",
                                "none",
                            ]
                            .into_iter()
                            .filter(|c| fill || *c != "none")
                            .enumerate()
                            .map(|(n, c)| {
                                self.button(
                                    &format!("{key}-{n}"),
                                    if c == "none" { "∅" } else { "●" },
                                    Change(if fill { Fill(c) } else { Ink(c) }),
                                    cx,
                                )
                            }),
                        ),
                    );
                }
            }
            pane = pane
                .child(self.field_view(Field::Source, cx))
                .child(self.field_view(Field::Link, cx));
            if !i.link.is_empty() {
                pane = pane
                    .child(div().text_xs().child(i.link.clone()))
                    .child(self.tool("open", Open, cx))
            }
        } else {
            pane = pane
                .child(caption("inspector"))
                .child(self.field_view(Field::Name, cx))
                .child(self.field_view(Field::Title, cx))
                .child(div().text_sm().child(self.label("hint")));
        }
        pane.child(caption("layers"))
            .children(
                self.model
                    .slide()
                    .items
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, i)| !model::background(i))
                    .map(|(n, i)| {
                        div()
                            .id(format!("slides-layer-{n}"))
                            .cursor_pointer()
                            .truncate()
                            .w_full()
                            .text_sm()
                            .rounded_md()
                            .p_1()
                            .when(self.model.selected.contains(&n), |d| {
                                d.bg(cx.theme().accent)
                            })
                            .child(format!("{}  {}", self.label(&i.kind), short(&i.text)))
                            .on_click(cx.listener(move |this, _, w, cx| this.run(Layer(n), w, cx)))
                    }),
            )
            .child(caption("private"))
            .into_any_element()
    }
    pub(super) fn press(
        &mut self,
        index: usize,
        resize: bool,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if let Err(e) = self.finish(window, cx) {
            self.fail(e, cx);
            return;
        }
        self.notice = None;
        self.focus.focus(window, cx);
        self.model.select(index, event.modifiers.shift && !resize);
        self.drag = None;
        if !resize && event.click_count >= 2 && self.model.slide().items[index].kind != "image" {
            self.model.selected = vec![index];
            self.start(Field::Text, window, cx);
        } else if self.model.selected.contains(&index) {
            self.drag = Some(Drag {
                start: event.position,
                scale: scale(self.area),
                motion: Motion {
                    resize,
                    dx: 0.,
                    dy: 0.,
                },
            });
        }
        cx.notify();
    }
    fn release(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut drag) = self.drag.take() {
            drag.update(event.position);
            if let Err(e) = self.model.motion(drag.motion) {
                self.fail(e, cx)
            }
            cx.notify();
        }
    }
    fn content(&self, i: &Item, w: f64, h: f64, f: f32) -> impl IntoElement {
        let unit = |v: f64| px(v as f32 * f);
        let mut body = div().relative().size_full();
        if i.kind != "arrow" {
            body = body.overflow_hidden();
        }
        let ink = paint(&i.color);
        if i.kind == "arrow" {
            let color = if i.fill == "none" {
                ink
            } else {
                paint(&i.fill)
            };
            let side = (w * w + h * h).sqrt() as f32 * f;
            let points = arrow_points(w, h, i.rotate);
            body = body.child(
                canvas(
                    |_, _, _| (),
                    move |b, (), window, _| {
                        let mut path = PathBuilder::fill();
                        for (n, (x, y)) in points.into_iter().enumerate() {
                            let p = point(b.left() + b.size.width * 0.5 + px(x as f32 * f),
                                          b.top() + b.size.height * 0.5 + px(y as f32 * f));
                            if n == 0 { path.move_to(p) } else { path.line_to(p) }
                        }
                        path.close();
                        if let Ok(p) = path.build() { window.paint_path(p, color) }
                    },
                )
                .absolute()
                .left(px((w as f32 * f - side) / 2.))
                .top(px((h as f32 * f - side) / 2.))
                .w(px(side)).h(px(side)),
            );
        } else if i.fill != "none" {
            body = body.child(
                div()
                    .absolute()
                    .size_full()
                    .bg(paint(&i.fill))
                    .opacity(if i.kind == "highlight" { 0.4 } else { 1. }),
            );
        } else if matches!(i.kind.as_str(), "rect" | "note" | "highlight") {
            body = body.border_1().border_color(ink);
        }
        if i.kind == "image" {
            if let Some(frame) = self.pictures.get(&i.src) {
                let [l, t, r, b] = i.crop.unwrap_or_default();
                let full_w = w / (1. - l - r).max(0.00001);
                let full_h = h / (1. - t - b).max(0.00001);
                body = body.child(
                    img(frame.clone())
                        .absolute()
                        .left(unit(-l * full_w))
                        .top(unit(-t * full_h))
                        .w(unit(full_w))
                        .h(unit(full_h))
                        .object_fit(ObjectFit::Fill),
                );
            } else {
                body = body
                    .bg(rgb(0xffedd5))
                    .text_color(rgb(0x9a3412))
                    .child(self.label("missing"))
            }
        } else {
            let font = unit(i.font_size).max(px(1.));
            body = body.child(
                div()
                    .relative()
                    .w_full()
                    .text_color(ink)
                    .text_size(font)
                    .line_height(font * 1.2)
                    .when(i.bold, |t| t.font_weight(FontWeight::BOLD))
                    .when(i.align == "center", |t| t.text_center())
                    .when(i.align == "right", |t| t.text_right())
                    .child(i.text.clone()),
            );
        }

        body
    }

    fn object(&self, n: usize, i: &Item, f: f32, cx: &Context<Self>) -> AnyElement {
        let selected = self.model.selected.contains(&n);
        let editing = self.field.as_ref().is_some_and(|(k, _)| *k == Field::Text)
            && self.model.selected.first() == Some(&n);
        let [x, y, w, h] = self
            .drag
            .as_ref()
            .filter(|_| selected)
            .map_or([i.x, i.y, i.w, i.h], |d| d.motion.geometry(i));
        let unit = |v: f64| px(v as f32 * f);
        let mut node = div()
            .id(format!("slides-object-{n}"))
            .absolute()
            .left(unit(x))
            .top(unit(y))
            .w(unit(w))
            .h(unit(h));
        if editing {
            let input_width = unit(w).max(px(136.)).min(unit(960.));
            let input_height = px(62.).min(unit(540.));
            return node
                .left(unit(x).clamp(px(0.), unit(960.) - input_width))
                .top(unit(y).clamp(px(0.), unit(540.) - input_height))
                .w(input_width)
                .min_h(input_height)
                .child(self.field_view(Field::Text, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .into_any_element();
        }
        node = node.child(self.content(i, w, h, f));
        if !model::background(i) {
            node = node.cursor_move().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, w, cx| this.press(n, false, e, w, cx)),
            );
        }
        if selected {
            node = node
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .border_2()
                        .border_color(rgb(BLUE)),
                )
                .child(
                    div()
                        .id(format!("slides-grip-{n}"))
                        .absolute()
                        .right(px(-4.))
                        .bottom(px(-4.))
                        .size(px(14.))
                        .rounded_sm()
                        .bg(rgb(BLUE))
                        .border_2()
                        .border_color(rgb(0xffffff))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e, w, cx| this.press(n, true, e, w, cx)),
                        ),
                );
        }
        node.into_any_element()
    }

    fn stage(&self, cx: &Context<Self>) -> AnyElement {
        let f = scale(self.area);
        let s = self.model.slide();
        let mut order: Vec<_> = s.items.iter().enumerate().collect();
        if self.field.as_ref().is_some_and(|(k, _)| *k == Field::Text) {
            order.sort_by_key(|(n, _)| self.model.selected.first() == Some(n));
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .items_center()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .child(self.measure(true, cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    if let Err(e) = this.finish(w, cx) {
                        this.fail(e, cx);
                        return;
                    }
                    this.focus.focus(w, cx);
                    this.model.selected.clear();
                    this.drag = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("slides-canvas")
                    .relative()
                    .flex_none()
                    .w(px(960. * f))
                    .h(px(540. * f))
                    .bg(paint(&s.background))
                    .shadow_md()
                    .overflow_hidden()
                    .children(order.into_iter().map(|(n, i)| self.object(n, i, f, cx))),
            )
            .into_any_element()
    }

    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let cmd = k.modifiers.platform || k.modifiers.control;
        let tool = match k.key.as_str() {
            "s" if cmd => Tool::Save(Format::Json, k.modifiers.shift),
            "escape" if self.field.is_some() => Tool::Cancel,
            _ if self.field.is_some() => return,
            "z" if cmd => Tool::Change(if k.modifiers.shift {
                Action::Redo
            } else {
                Action::Undo
            }),
            "y" if cmd => Tool::Change(Action::Redo),
            "backspace" | "delete" if !self.model.selected.is_empty() => {
                Tool::Change(Action::Delete)
            }
            _ => return,
        };
        cx.stop_propagation();
        self.run(tool, w, cx);
    }
}

impl gpui_kit::Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = self.width < 640.;
        let show = self.width >= 900. || self.panel;
        let m = &self.model;
        let locked =
            m.deck().slides.iter().flat_map(|s| &s.items).any(|i| {
                (i.rotate != 0. && i.kind != "arrow") || (i.kind == "image" && i.src.is_empty()) || i.kind == "raw"
            });
        let bar = h_flex()
            .id("slides-strip")
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .gap_1()
            .px_2()
            .py_1()
            .child(div().flex_none().text_sm().child(format!(
                "{} / {}   ·   {:.0}%",
                m.page + 1,
                m.deck().slides.len(),
                scale(self.area) * 100.
            )))
            .child(self.tool("duplicate", Tool::Change(Action::Duplicate), cx))
            .child(self.button("previous", "←", Tool::Change(Action::Shift(-1)), cx))
            .child(self.button("next", "→", Tool::Change(Action::Shift(1)), cx))
            .child(self.tool("remove", Tool::Change(Action::Remove), cx))
            .child(div().flex_none().text_sm().child(short(&m.deck().title)));
        let center = v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .child(bar)
            .child(self.stage(cx))
            .child(
                div()
                    .w_full()
                    .p_2()
                    .child(self.field_view(Field::Notes, cx)),
            );
        v_flex()
            .id("slides-workspace")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some(drag) = &mut this.drag {
                    if e.pressed_button == Some(MouseButton::Left) {
                        drag.update(e.position)
                    } else {
                        this.drag = None
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(self.measure(false, cx))
            .child(self.ribbon(cx))
            .when(compact, |v| v.child(self.rail(true, cx)))
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_hidden()
                    .when(!compact, |row| row.child(self.rail(false, cx)))
                    .when(!compact || !show, |row| row.child(center))
                    .when(show, |row| row.child(self.inspector(cx))),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .w_full()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .when(locked, |d| d.child(div().child(self.label("warning"))))
                    .child(self.label("private")),
            )
    }
}
