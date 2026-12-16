use super::{Action, Screen, Studio};
use crate::{
    reading::slides::{Content, Deck, Format, Origin, Picture, Rect, Slide, HEIGHT, WIDTH},
    sizes::touch_button,
};
use fuzukue_i18n::FluentArgs;
use gpui_kit::{
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Textarea,
        v_flex, ActiveTheme as _,
    },
    div, img,
    prelude::*,
    px, rgb, AnyElement, Context, Image, ImageFormat, ObjectFit, Window,
};
use std::sync::Arc;

impl Studio {
    fn button(&self, key: &'static str, a: Action, cx: &Context<Self>) -> Button {
        touch_button(key.trim_start_matches("fuzukue-client-").to_owned())
            .ghost()
            .disabled(self.busy)
            .child(self.locale.text(key))
            .on_click(cx.listener(move |this, _, window, cx| this.act(a, window, cx)))
    }

    fn import_view(&self, deck: &Deck, cx: &Context<Self>) -> AnyElement {
        let mut list = v_flex()
            .flex_none()
            .gap_2()
            .child(
                div()
                    .font_semibold()
                    .child(self.locale.text("fuzukue-client-slides-select")),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.locale.text("fuzukue-client-slides-local")),
            );
        for (i, (key, slide)) in self.choices.slides.iter().enumerate() {
            list = list.child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .p_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(self.button(key, Action::Import(i), cx))
                            .child(div().text_sm().child(self.label(&slide.origin))),
                    )
                    .child(div().child(slide.items[0].text().unwrap_or_default().to_owned())),
            );
        }
        if let Some((_, page)) = &self.choices.pdf {
            list = list
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(self.button("fuzukue-client-slides-page", Action::Page(false), cx))
                        .child(self.label(&Origin::Page(*page)))
                        .when(self.choices.area.is_some(), |d| {
                            d.child(self.button(
                                "fuzukue-client-slides-crop",
                                Action::Page(true),
                                cx,
                            ))
                        }),
                )
                .child(
                    div()
                        .text_sm()
                        .child(self.locale.text("fuzukue-client-slides-background")),
                );
        }
        if self.choices.tex.is_some() {
            list = list
                .child(h_flex().child(self.button(
                    "fuzukue-client-slides-frames",
                    Action::Frames,
                    cx,
                )))
                .child(
                    div()
                        .text_sm()
                        .child(self.locale.text("fuzukue-client-slides-tex")),
                );
        }
        list.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(self.button("fuzukue-client-slides-blank", Action::Blank, cx))
                .when(!deck.slides.is_empty(), |d| {
                    d.child(
                        self.button(
                            "fuzukue-client-slides-resume",
                            Action::Screen(Screen::Edit),
                            cx,
                        )
                        .primary(),
                    )
                }),
        )
        .into_any_element()
    }

    fn preview(
        &self,
        slide: &Slide,
        width: f32,
        editable: bool,
        background: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = width / WIDTH as f32;
        let position = |rect: Rect| {
            div()
                .absolute()
                .left(px(rect.x as f32 * scale))
                .top(px(rect.y as f32 * scale))
                .w(px(rect.w as f32 * scale))
                .h(px(rect.h as f32 * scale))
        };
        let image = |pic: &Picture| {
            pic.bytes().ok().map(|bytes| {
                img(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
                    .size_full()
                    .object_fit(ObjectFit::Fill)
            })
        };
        let mut paper = div()
            .id("slides-paper")
            .flex_none()
            .relative()
            .overflow_hidden()
            .w(px(width))
            .h(px(scale * HEIGHT as f32))
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(0xffffff))
            .text_color(rgb(0x142334));
        if let Some(pic) = slide.background.as_ref().filter(|_| background) {
            let pixels = pic.bytes().ok().and_then(|bytes| {
                Arc::new(Image::from_bytes(ImageFormat::Png, bytes)).use_render_image(window, cx)
            });
            let rect = position(pic.fit(Rect::new(0, 0, WIDTH, HEIGHT)));
            paper = paper.child(if let Some(data) = pixels {
                rect.child(
                    img(data)
                        .id("slides-page-image")
                        .size_full()
                        .object_fit(ObjectFit::Fill),
                )
            } else {
                rect.bg(cx.theme().muted)
                    .child(self.locale.text("fuzukue-client-slides-busy"))
            });
        }
        for (i, item) in slide.items.iter().enumerate() {
            let mut el = position(item.rect);
            match &item.content {
                Content::Box { filled: true } => el = el.bg(rgb(0xb7dcf8)),
                Content::Box { filled: false } => el = el.border_2().border_color(rgb(0x28669b)),
                Content::Image(pic) => el = el.children(image(pic)),
                _ => {
                    let size = scale * item.size() as f32;
                    el = el
                        .text_size(px(size))
                        .line_height(px(size * 1.25))
                        .child(item.lines().join("\n"));
                }
            }
            paper = paper.child(el.id(format!("slides-layer-{i}")).when(editable, |d| {
                d.cursor_pointer()
                    .when(i == self.selected, |d| {
                        d.border_1().border_color(cx.theme().primary)
                    })
                    .on_click(cx.listener(move |this, _, w, cx| this.act(Action::Select(i), w, cx)))
            }));
        }
        paper.into_any_element()
    }

    fn inspector(&self, slide: &Slide, cx: &Context<Self>) -> AnyElement {
        let mut panel = v_flex()
            .gap_2()
            .flex_none()
            .min_w_0()
            .p_2()
            .bg(cx.theme().muted)
            .rounded_md();
        if let Some(draft) = &self.draft {
            let label = self.locale.text(if draft.citation {
                "fuzukue-client-slides-citation"
            } else {
                "fuzukue-client-slides-text"
            });
            return panel
                .child(div().font_semibold().child(label))
                .child(
                    div()
                        .h(px(142.))
                        .id("slides-input")
                        .child(Textarea::new(&draft.text).aria_label(label).h_full()),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(self.button("fuzukue-client-slides-cancel", Action::Cancel, cx))
                        .child(
                            self.button("fuzukue-client-slides-apply", Action::Apply, cx)
                                .primary(),
                        ),
                )
                .into_any_element();
        }
        panel = panel.child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(self.button("fuzukue-client-slides-text", Action::AddText(false), cx))
                .child(self.button("fuzukue-client-slides-box", Action::Box, cx))
                .child(self.button("fuzukue-client-slides-picture", Action::Paste(false), cx))
                .child(self.button("fuzukue-client-slides-citation", Action::AddText(true), cx)),
        );
        let mut layers = h_flex()
            .flex_wrap()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .pt_2();
        for (i, item) in slide.items.iter().enumerate() {
            let key = match item.content {
                Content::Text(_) => "fuzukue-client-slides-text",
                Content::Box { .. } => "fuzukue-client-slides-box",
                Content::Image(_) => "fuzukue-client-slides-image",
                Content::Citation(_) => "fuzukue-client-slides-citation",
            };
            layers = layers.child(
                touch_button(format!("slides-select-{i}"))
                    .ghost()
                    .selected(i == self.selected)
                    .child(format!("{} · {}", i + 1, self.locale.text(key)))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.act(Action::Select(i), w, cx)),
                    ),
            );
        }
        panel = panel.child(layers);
        if let Some(el) = slide.items.get(self.selected) {
            let Rect { x, y, w, h } = el.rect;
            let mut controls = h_flex().flex_wrap().gap_1().max_w(px(225.));
            for (key, text, delta) in [
                ("fuzukue-client-slides-left", "←", (-12, 0, 0, 0)),
                ("fuzukue-client-slides-up", "↑", (0, -12, 0, 0)),
                ("fuzukue-client-slides-down", "↓", (0, 12, 0, 0)),
                ("fuzukue-client-slides-right", "→", (12, 0, 0, 0)),
                ("fuzukue-client-slides-narrow", "↔ −", (0, 0, -12, 0)),
                ("fuzukue-client-slides-wide", "↔ +", (0, 0, 12, 0)),
                ("fuzukue-client-slides-short", "↕ −", (0, 0, 0, -12)),
                ("fuzukue-client-slides-tall", "↕ +", (0, 0, 0, 12)),
            ] {
                let (dx, dy, dw, dh) = delta;
                controls = controls.child(
                    touch_button(key.trim_start_matches("fuzukue-client-").to_owned())
                        .ghost()
                        .child(text)
                        .tooltip(self.locale.text(key))
                        .accessibility_label(self.locale.text(key))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.act(Action::Adjust(dx, dy, dw, dh), w, cx)
                        })),
                );
            }
            let edit = match el.content {
                Content::Box { .. } => {
                    self.button("fuzukue-client-slides-fill", Action::Change, cx)
                }
                Content::Image(_) => {
                    self.button("fuzukue-client-slides-replace", Action::Paste(true), cx)
                }
                _ => self.button("fuzukue-client-slides-change", Action::Change, cx),
            };
            panel = panel
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(edit.primary())
                        .child(self.button("fuzukue-client-slides-remove", Action::Delete, cx)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("({x}, {y})   {w} × {h}")),
                )
                .child(controls);
        }
        panel
            .child(h_flex().child(self.button(
                "fuzukue-client-slides-delete",
                Action::DeleteSlide,
                cx,
            )))
            .into_any_element()
    }

    fn review(&self, deck: &Deck, include: bool, cx: &Context<Self>) -> AnyElement {
        let mut args = FluentArgs::new();
        let pages = deck
            .slides
            .iter()
            .filter(|s| s.background.is_some())
            .count();
        let images = deck
            .slides
            .iter()
            .flat_map(|s| &s.items)
            .filter(|item| matches!(item.content, Content::Image(_)))
            .count();
        args.set("count", deck.slides.len());
        args.set("pages", pages);
        args.set("images", images);
        v_flex()
            .flex_none()
            .gap_2()
            .id("slides-review")
            .p_3()
            .bg(cx.theme().muted)
            .rounded_md()
            .child(
                div()
                    .font_semibold()
                    .child(self.locale.format("fuzukue-client-slides-summary", &args)),
            )
            .child(
                div()
                    .text_sm()
                    .child(self.locale.text("fuzukue-client-slides-privacy")),
            )
            .when(pages > 0, |d| {
                d.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            self.button(
                                "fuzukue-client-slides-excluded",
                                Action::Screen(Screen::Review(false)),
                                cx,
                            )
                            .selected(!include),
                        )
                        .child(
                            self.button(
                                "fuzukue-client-slides-included",
                                Action::Screen(Screen::Review(true)),
                                cx,
                            )
                            .selected(include),
                        ),
                )
            })
            .child(
                div()
                    .text_sm()
                    .child(self.locale.text("fuzukue-client-slides-approx")),
            )
            .when(deck.manuscript.is_some(), |d| {
                d.child(
                    div()
                        .text_sm()
                        .child(self.locale.text("fuzukue-client-slides-tex")),
                )
            })
            .child(
                div()
                    .text_sm()
                    .child(self.locale.text("fuzukue-client-slides-destination")),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        self.button("fuzukue-client-slides-pdf", Action::Export(Format::Pdf), cx)
                            .primary(),
                    )
                    .child(
                        self.button(
                            "fuzukue-client-slides-pptx",
                            Action::Export(Format::Pptx),
                            cx,
                        )
                        .primary(),
                    )
                    .child(
                        self.button(
                            "fuzukue-client-slides-beamer",
                            Action::Export(Format::Beamer),
                            cx,
                        )
                        .primary(),
                    ),
            )
            .into_any_element()
    }
}

impl gpui_kit::Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.reader.upgrade().map_or(500., |r| r.read(cx).width);
        let mut root = v_flex()
            .size_full()
            .min_h_0()
            .gap_2()
            .p_2()
            .id("slides-studio")
            .overflow_y_scroll();
        let mut top = h_flex().flex_none().gap_1().flex_wrap().child(self.button(
            "fuzukue-client-slides-back",
            Action::Return,
            cx,
        ));
        let Some(deck) = &self.deck else {
            return root
                .child(top)
                .child(self.locale.text("fuzukue-client-slides-failed"));
        };
        let count = deck.slides.len();
        if self.draft.is_none() {
            if self.screen != Screen::Import {
                top = top.child(self.button(
                    "fuzukue-client-slides-add",
                    Action::Screen(Screen::Import),
                    cx,
                ));
            }
            if self.screen == Screen::Edit {
                top = top
                    .child(
                        self.button("fuzukue-client-slides-undo", Action::Undo, cx)
                            .disabled(self.history.is_empty() || self.busy),
                    )
                    .when(count > 0, |d| {
                        d.child(
                            self.button(
                                "fuzukue-client-slides-export",
                                Action::Screen(Screen::Review(false)),
                                cx,
                            )
                            .primary(),
                        )
                    });
            } else if count > 0 && self.screen != Screen::Import {
                top = top.child(self.button(
                    "fuzukue-client-slides-edit",
                    Action::Screen(Screen::Edit),
                    cx,
                ));
            }
        }
        root = root.child(top);
        if let Some(notice) = self
            .notice
            .or(self.busy.then_some("fuzukue-client-slides-busy"))
        {
            root = root.child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(self.locale.text(notice)),
            );
        }
        if self.draft.is_none() && (self.screen == Screen::Import || count == 0) {
            return root.child(self.import_view(deck, cx));
        }
        let slide = &deck.slides[self.current];
        let edit = matches!(self.screen, Screen::Edit | Screen::Import);
        let background = self.screen != Screen::Review(false);
        let controls = if let Screen::Review(include) = self.screen {
            self.review(deck, include, cx)
        } else {
            self.inspector(slide, cx)
        };
        let side = width > 820.;
        let paper_width = (width - if side { 366. } else { 24. }).clamp(120., 880.);
        let mut bar = h_flex().gap_1().flex_wrap().flex_none();
        if self.draft.is_none() {
            bar = bar
                .child(
                    self.button(
                        "fuzukue-client-slides-prev",
                        Action::Go(self.current.saturating_sub(1)),
                        cx,
                    )
                    .disabled(self.current == 0 || self.busy),
                )
                .child(format!("{} / {count}", self.current + 1))
                .child(
                    self.button(
                        "fuzukue-client-slides-next",
                        Action::Go(self.current + 1),
                        cx,
                    )
                    .disabled(self.current + 1 >= count || self.busy),
                );
        }
        bar = bar.child(div().text_sm().child(format!(
            "{} · {}",
            self.label(&slide.origin),
            deck.source.sha256.chars().take(12).collect::<String>()
        )));
        let canvas = v_flex()
            .flex_none()
            .gap_2()
            .child(bar)
            .child(self.preview(
                slide,
                paper_width,
                edit && self.draft.is_none(),
                background,
                window,
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.locale.text("fuzukue-client-slides-local")),
            )
            .when(edit && deck.manuscript.is_some(), |d| {
                d.child(
                    div()
                        .text_sm()
                        .child(self.locale.text("fuzukue-client-slides-tex")),
                )
            });
        root.child(
            div()
                .flex()
                .flex_none()
                .gap_3()
                .when(!side, |d| d.flex_col())
                .child(canvas.w(px(paper_width)))
                .child(div().when(side, |d| d.w(px(330.))).child(controls)),
        )
    }
}
