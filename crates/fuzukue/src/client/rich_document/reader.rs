use fuzukue_rich_document::Element;
use gpui_kit::{
    Context, Div, Role, Window,
    base::{Selectable as _, StyledExt as _},
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
    },
    div,
    prelude::*,
    px,
};

use super::{Region, Viewer, attr, column};

impl Viewer {
    pub(super) fn reading_only(&self) -> bool {
        self.read_only || self.document.reader().is_some()
    }

    pub(super) fn reader_wide(&self, window: &Window) -> bool {
        let available = window.viewport_size().width - self.horizontal_inset;
        available - self.reference_width(available) >= px(super::WIDE_WIDTH)
    }

    pub(super) fn reader_section(
        &self,
        element: &Element,
        region: Region,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        column()
            .gap_3()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .when_some(attr(element, "title"), |section, title| {
                section.child(
                    div()
                        .id(format!("reader-section-title-{}", element.range.start))
                        .role(Role::Heading)
                        .aria_level(2)
                        .text_lg()
                        .font_semibold()
                        .child(title.to_owned()),
                )
            })
            .child(self.children(element, region, cx))
    }

    pub(super) fn reader_details(
        &self,
        element: &Element,
        region: Region,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let key = element.range.start;
        let open = self.opened_details.contains(&key);
        let title = attr(element, "title")
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| self.locale().text("editor-reader-details"));
        let action = self.locale().text(if open {
            "editor-reader-hide"
        } else {
            "editor-reader-show"
        });
        column()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().min_w_0().font_semibold().child(title.to_owned()))
                    .child(
                        Button::new(format!("reader-details-{key}"))
                            .label(action)
                            .accessibility_label(format!("{action} · {title}"))
                            .outline()
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.opened_details.remove(&key) {
                                    this.opened_details.insert(key);
                                }
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |details| {
                details.child(self.children(element, region, cx))
            })
    }

    pub(super) fn reader_outline_button(&self, cx: &Context<Self>) -> Button {
        Button::new("rich-reader-outline-toggle")
            .label(self.locale().text("editor-reader-contents"))
            .outline()
            .small()
            .selected(self.outline_open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.outline_open = !this.outline_open;
                cx.notify();
            }))
    }

    pub(super) fn reader_frame(&self, content: Div, wide: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let reader_start = self.document.reader().unwrap().range.start;
        let mut links = self.document.reader_sections().peekable();
        if links.peek().is_none() || (!wide && !self.outline_open) {
            return content;
        }
        let outline = div()
            .id("rich-reader-outline")
            .role(Role::Navigation)
            .aria_label(self.locale().text("editor-reader-contents"))
            .flex()
            .flex_col()
            .flex_none()
            .min_h_0()
            .gap_1()
            .p_3()
            .overflow_y_scroll()
            .bg(theme.muted)
            .border_color(theme.border)
            .when(wide, |nav| {
                nav.w(px(215.)).h_full().border_r_1().child(
                    div()
                        .px_2()
                        .pb_2()
                        .font_semibold()
                        .child(self.locale().text("editor-reader-contents")),
                )
            })
            .when(!wide, |nav| nav.max_h(px(190.)).border_b_1())
            .children(links.map(|(id, title)| {
                let id = id.to_owned();
                Button::new(format!("reader-outline-{id}"))
                    .label(title.to_owned())
                    .ghost()
                    .small()
                    .selected(self.selected.as_deref() == Some(id.as_str()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.outline_open = false;
                        this.jump(&id, reader_start, window, cx);
                    }))
            }));
        div()
            .flex()
            .when(!wide, |frame| frame.flex_col())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(outline)
            .child(content)
    }
}
