use fuzukue_i18n::FluentArgs;
use gpui_kit::{
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{button::ButtonVariants as _, h_flex, input::Textarea, v_flex, ActiveTheme as _},
    div,
    prelude::*,
    px, AnyElement, Context, HighlightStyle, InteractiveText, StyledText, Window,
};

use super::{Document, PdfView, Reader, COLORS};
use crate::{
    reading::{Anchor, Paragraph},
    sizes::touch_button,
};

impl gpui_kit::Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(studio) = self.studio.as_ref().filter(|_| self.showing_studio) {
            return studio.clone().into_any_element();
        }
        // The pane measurement arrives a frame after a window resize.
        let width = self.width.min(f32::from(window.viewport_size().width));
        let stacked = width < 730.;
        let panel_width = (width * 0.4).clamp(314., 530.);
        let source_width = if stacked || !self.panel {
            width
        } else {
            width - panel_width
        };
        let source = match &self.document {
            Document::Pdf(pdf) => {
                PdfView::in_pane(pdf.clone(), px(source_width), None).into_any_element()
            }
            Document::Text(text, ranges) => {
                let mut original = self.font.styled(
                    div()
                        .id("reading-text")
                        .size_full()
                        .track_scroll(&self.original_scroll)
                        .overflow_y_scroll()
                        .p_3(),
                );
                let mut end = 0;
                for (i, range) in ranges.iter().enumerate() {
                    original = original.child(
                        div()
                            .id(format!("reading-source-{i}"))
                            .child(text[end..range.start].to_owned())
                            .child(
                                div()
                                    .id(format!("reading-source-paragraph-{i}"))
                                    .cursor_pointer()
                                    .rounded_md()
                                    .p_2()
                                    .when(self.active == Some(i), |d| d.bg(cx.theme().muted))
                                    .hover(|d| d.bg(cx.theme().accent))
                                    .child(text[range.clone()].to_owned())
                                    .on_click(cx.listener(move |this, _, _, cx| this.jump(i, cx))),
                            ),
                    );
                    end = range.end;
                }
                original.child(text[end..].to_owned()).into_any_element()
            }
        };
        div()
            .flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .when(stacked, |root| root.flex_col())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(source),
            )
            .when(self.panel, |root| {
                root.child(
                    v_flex()
                        .id("reading-panel")
                        .min_w_0()
                        .min_h_0()
                        .when(stacked, |d| d.flex_1().w_full().border_t_1())
                        .when(!stacked, |d| {
                            d.flex_none().w(px(panel_width)).h_full().border_l_1()
                        })
                        .border_color(cx.theme().border)
                        .overflow_hidden()
                        .child(self.panel_contents(cx)),
                )
            })
            .into_any_element()
    }
}

impl Reader {
    pub(in crate::files_tab) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.panel = self.showing_studio || self.show_paper || !self.panel;
        self.show_paper = false;
        self.showing_studio = false;
        cx.notify();
    }

    pub(super) fn page_label(&self, page: usize) -> String {
        let mut args = FluentArgs::new();
        args.set("page", page);
        self.locale.format("fuzukue-client-reading-page", &args)
    }

    fn panel_contents(&self, cx: &Context<Self>) -> AnyElement {
        if self.show_paper {
            return self.paper_panel(cx);
        }
        let t = |k| self.locale.text(k);
        let mut panel = v_flex()
            .id("reading-content")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.panel_scroll)
            .gap_3()
            .p_3();
        for (show, message) in [
            (self.invalid_study, "fuzukue-client-reading-invalid"),
            (self.book.is_none(), "fuzukue-client-reading-damaged"),
            (self.save_failed, "fuzukue-client-reading-failed"),
        ] {
            if show {
                panel = panel.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(t(message)),
                );
            }
        }
        if let Some(draft) = &self.draft {
            panel = panel.child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .child(div().text_sm().font_semibold().child(format!(
                        "{} · {}",
                        t("fuzukue-client-reading-note"),
                        self.page_label(draft.anchor.page())
                    )))
                    .child(
                        div().id("reading-editor").h(px(94.)).child(
                            Textarea::new(&draft.input)
                                .aria_label(t("fuzukue-client-reading-note"))
                                .h_full(),
                        ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_1()
                            .child(
                                touch_button("reading-cancel")
                                    .ghost()
                                    .child(t("fuzukue-client-cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.draft = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                touch_button("reading-save")
                                    .primary()
                                    .child(t("fuzukue-client-document-save"))
                                    .on_click(cx.listener(|this, _, _, cx| this.save_note(cx))),
                            ),
                    ),
            );
        }
        if let Some(anchor) = &self.selected {
            if let Some(book) = &self.book {
                let entry = book.find(anchor);
                let mut mark = v_flex()
                    .id("reading-selected")
                    .flex_none()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_l_2()
                    .border_color(entry.map_or(cx.theme().primary, |e| e.color.fill()))
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(self.page_label(anchor.page())),
                    );
                if let Anchor::Quote { quote, .. } = anchor {
                    mark = mark.child(self.font.styled(div()).child(quote.clone()));
                }
                if self.draft.is_none() {
                    let remove = anchor.clone();
                    mark = mark.child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .children(COLORS.into_iter().enumerate().map(|(i, color)| {
                                let target = anchor.clone();
                                let note = entry.map(|e| e.note.clone()).unwrap_or_default();
                                touch_button(format!("reading-color-{i}"))
                                    .ghost()
                                    .selected(entry.is_some_and(|e| color == e.color))
                                    .child(div().rounded_full().size(px(20.)).bg(color.fill()))
                                    .tooltip(color.label(self.locale))
                                    .accessibility_label(color.label(self.locale))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.save(target.clone(), Some((color, note.clone())), cx)
                                    }))
                            }))
                            .when(entry.is_some(), |row| {
                                row.child(
                                    touch_button("reading-remove")
                                        .ghost()
                                        .child(t("fuzukue-client-reading-remove"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.save(remove.clone(), None, cx)
                                        })),
                                )
                            }),
                    );
                }
                panel = panel.child(mark.child(self.note(anchor.clone(), "reading-mark-note", cx)));
            }
        }
        if !self.study.0.is_empty() {
            let mut sections = h_flex()
                .id("reading-sections")
                .flex_none()
                .w_full()
                .overflow_x_scroll()
                .gap_1();
            let current = self.active.and_then(|i| self.study.0.get(i));
            for (i, p) in self.study.0.iter().enumerate() {
                if i > 0 && self.study.0[i - 1].section == p.section {
                    continue;
                }
                let title = if p.title.is_empty() {
                    &p.section
                } else {
                    &p.title
                };
                sections = sections.child(
                    touch_button(format!("reading-section-{i}"))
                        .ghost()
                        .flex_none()
                        .selected(current.is_some_and(|c| c.section == p.section))
                        .child(div().max_w(px(210.)).truncate().child(title.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| this.jump(i, cx))),
                );
            }
            panel = panel.child(sections);
            if let Some(i) = self.active {
                panel = panel.child(self.paragraph(i, &self.study.0[i], cx));
            } else {
                panel = panel.child(div().text_sm().child(t("fuzukue-client-reading-no-page")));
            }
        }
        if let Some(book) = &self.book {
            let mut list = v_flex().flex_none().gap_1();
            let mut any = false;
            for entry in &book.entries {
                let label = match &entry.anchor {
                    Anchor::Quote { quote, .. } => quote.as_str(),
                    Anchor::Area { .. } => t("fuzukue-client-reading-region"),
                    Anchor::Paragraph { .. } => continue,
                };
                any = true;
                let anchor = entry.anchor.clone();
                let id = entry.id;
                list = list.child(
                    touch_button(format!("reading-entry-{}", entry.id))
                        .ghost()
                        .w_full()
                        .justify_start()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(
                                    div()
                                        .size(px(12.))
                                        .rounded_full()
                                        .flex_none()
                                        .bg(entry.color.fill()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_sm()
                                        .child(self.page_label(anchor.page())),
                                )
                                .child(div().flex_1().min_w_0().truncate().text_left().child(
                                    if entry.note.is_empty() {
                                        label.to_owned()
                                    } else {
                                        entry.note.clone()
                                    },
                                )),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Document::Pdf(pdf) = &this.document {
                                pdf.update(cx, |pdf, cx| pdf.reveal_highlight_id(id, cx));
                            }
                            this.show_mark(anchor.clone(), cx);
                        })),
                );
            }
            if any || self.study.0.is_empty() {
                panel = panel
                    .child(
                        div()
                            .font_semibold()
                            .text_sm()
                            .child(t("fuzukue-client-reading-marks")),
                    )
                    .child(list)
                    .when(!any, |d| {
                        d.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("fuzukue-client-reading-hint")),
                        )
                    });
            }
        }
        panel.into_any_element()
    }

    fn note(&self, anchor: Anchor, id: &'static str, cx: &Context<Self>) -> AnyElement {
        let entry = self.book.as_ref().and_then(|book| book.find(&anchor));
        let mut note = v_flex().gap_1().flex_none();
        if let Some(entry) = entry.filter(|e| !e.note.is_empty()) {
            note = note.child(self.font.styled(div()).child(entry.note.clone()));
        }
        if self.draft.is_none() && self.book.is_some() {
            note = note.child(
                touch_button(id)
                    .ghost()
                    .w_full()
                    .justify_start()
                    .child(
                        self.locale
                            .text(if entry.is_some_and(|e| !e.note.is_empty()) {
                                "fuzukue-client-reading-edit"
                            } else {
                                "fuzukue-client-reading-add"
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit(anchor.clone(), window, cx)
                    })),
            );
        }
        note.into_any_element()
    }

    fn paragraph(&self, i: usize, p: &Paragraph, cx: &Context<Self>) -> AnyElement {
        let count = self.study.0.len();
        let muted = cx.theme().muted_foreground;
        let mut card = v_flex()
            .id(format!("reading-paragraph-{i}"))
            .gap_2()
            .flex_none()
            .child(
                h_flex()
                    .justify_between()
                    .gap_1()
                    .child(
                        touch_button("reading-prev")
                            .ghost()
                            .disabled(i == 0)
                            .child("‹")
                            .accessibility_label(self.locale.text("fuzukue-client-reading-prev"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.jump(i.saturating_sub(1), cx)
                            })),
                    )
                    .child(
                        touch_button("reading-jump")
                            .ghost()
                            .child(format!(
                                "{}  ·  {} / {}",
                                self.page_label(p.page),
                                i + 1,
                                count
                            ))
                            .tooltip(self.locale.text("fuzukue-client-reading-jump"))
                            .on_click(cx.listener(move |this, _, _, cx| this.jump(i, cx))),
                    )
                    .child(
                        touch_button("reading-next")
                            .ghost()
                            .disabled(i + 1 == count)
                            .child("›")
                            .accessibility_label(self.locale.text("fuzukue-client-reading-next"))
                            .on_click(cx.listener(move |this, _, _, cx| this.jump(i + 1, cx))),
                    ),
            );
        for (key, text) in [
            ("fuzukue-client-reading-translation", &p.translation),
            ("fuzukue-client-reading-explanation", &p.explanation),
            ("fuzukue-client-reading-margin", &p.notes),
        ] {
            if text.is_empty() {
                continue;
            }
            let hits = p.terms(text);
            let style = HighlightStyle {
                color: Some(cx.theme().primary),
                font_weight: Some(gpui_kit::FontWeight::SEMIBOLD),
                underline: Some(gpui_kit::UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                }),
                ..Default::default()
            };
            let selection=self.study_selection.as_ref().filter(|(index,_)|*index==i && key=="fuzukue-client-reading-explanation");
            let mut spans:Vec<_>=hits.iter().filter(|(r,_)|selection.is_none_or(|(_,s)|r.end<=s.start || r.start>=s.end))
                .map(|(r,_)|(r.clone(),style)).collect();
            if let Some((_,range))=selection {
                spans.push((range.clone(),HighlightStyle{
                    background_color:Some(cx.theme().primary.opacity(0.25)),..Default::default()
                }));
                spans.sort_by_key(|(r,_)|r.start);
            }
            let styled=StyledText::new(text.clone()).with_highlights(spans);
            let reader = cx.weak_entity();
            let rich = InteractiveText::new(key, styled).on_click(
                hits.iter().map(|(r, _)| r.clone()).collect(),
                move |index, _, cx| {
                    let _ = reader.update(cx, |this, cx| this.define(&hits[index].1, cx));
                },
            );
            card = card
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(muted)
                        .child(self.locale.text(key)),
                )
                .child(self.font.styled(div()).child(rich));
        }
        if !p.glossary.is_empty() {
            card = card.child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(self.locale.text("fuzukue-client-reading-terms")),
                    )
                    .children(p.glossary.keys().enumerate().map(|(i, term)| {
                        let term = term.clone();
                        touch_button(format!("reading-term-{i}"))
                            .ghost()
                            .selected(self.term.as_ref() == Some(&term))
                            .child(term.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.define(&term, cx)))
                    })),
            );
            if let Some(definition) = self.term.as_ref().and_then(|term| p.glossary.get(term)) {
                card = card.child(
                    self.font
                        .styled(
                            div()
                                .id("reading-definition")
                                .rounded_md()
                                .bg(cx.theme().muted)
                                .p_2(),
                        )
                        .child(definition.clone()),
                );
            }
        }
        card.child(self.note(p.anchor(), "reading-paragraph-note", cx))
            .into_any_element()
    }

    pub(super) fn define(&mut self, term: &str, cx: &mut Context<Self>) {
        self.term = (self.term.as_deref() != Some(term)).then(|| term.to_owned());
        cx.notify();
    }
}
