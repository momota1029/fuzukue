use super::*;
use crate::{
    research::{Board, Draft, ResearchQuestion},
    sizes::touch_button,
    Client,
};
use gpui_kit::{
    base::Disableable as _,
    component::{button::ButtonVariants as _, h_flex, v_flex, ActiveTheme as _},
    div,
    prelude::*,
    AnyElement, Context,
};

pub(super) fn label(l: Locale, location: &Location) -> String {
    match location {
        Location::PdfPage { page } => format!("PDF · p. {page}"),
        Location::PdfRegion { page, .. } => {
            format!("PDF · p. {page} · {}", l.text("research-source-region"))
        }
        Location::Utf8Span { bytes } => format!(
            "{} {}–{}",
            l.text("research-source-bytes"),
            bytes.range().start,
            bytes.range().end
        ),
        _ => l.text(UNSUPPORTED).to_owned(),
    }
}

fn caption(locale: Locale, source: &Reference) -> String {
    format!(
        "{}  ·  {}",
        label(locale, source.location()),
        &source.sha256()[..8]
    )
}

impl Client {
    pub(in crate::research) fn draft_sources(
        &self,
        board: &Board,
        draft: &Draft,
        thread: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let mut panel = v_flex().w_full().gap_1().min_w_0();
        let base = board
            .entry(&draft.id)
            .filter(|e| e.question.revision == draft.revision)
            .map(|e| &e.question.content.sources);
        let enabled =
            board.ready() && (draft.sources.is_some() || draft.revision == 0 || base.is_some());
        for (index, source) in draft
            .sources
            .as_ref()
            .or(base)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = draft.id.clone();
            panel = panel.child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .child(caption(l, source)),
                    )
                    .child(
                        touch_button(format!("source-remove-{index}"))
                            .ghost()
                            .label(l.text("research-source-remove"))
                            .disabled(!enabled)
                            .on_click(cx.listener(move |client, _, _, cx| {
                                if let Some(sources) = client.draft_references(&id) {
                                    if index >= sources.len() {
                                        return;
                                    }
                                    let removed = sources.remove(index);
                                    let board = client.research.board_mut().unwrap();
                                    if let Some(draft) = &mut board.local.draft {
                                        draft.reviews.retain(|r| r.source != removed);
                                    }
                                    board.persist();
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        let thread = thread.to_owned();
        let question = draft.id.clone();
        panel
            .child(
                v_flex()
                    .w_full()
                    .items_start()
                    .gap_1()
                    .child(
                        touch_button("source-add")
                            .outline()
                            .label(l.text("research-source-add"))
                            .disabled(!enabled)
                            .on_click(cx.listener(move |client, _, window, cx| {
                                if client.draft_references(&question).is_some() {
                                    client.source_sheet(
                                        thread.clone(),
                                        question.clone(),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        div()
                            .id("source-privacy")
                            .w_full()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .whitespace_normal()
                            .child(l.text("research-source-private")),
                    ),
            )
            .into_any_element()
    }

    fn draft_references(&mut self, id: &str) -> Option<&mut Vec<Reference>> {
        let board = self.research.board_mut()?;
        if !board.ready() {
            return None;
        }
        let draft = board.local.draft.as_ref().filter(|d| d.id == id)?;
        if draft.sources.is_none() {
            let base = if draft.revision == 0 {
                vec![]
            } else {
                board
                    .entry(id)
                    .filter(|e| e.question.revision == draft.revision)?
                    .question
                    .content
                    .sources
                    .clone()
            };
            board.local.draft.as_mut()?.sources = Some(base);
        }
        board.local.draft.as_mut()?.sources.as_mut()
    }

    pub(crate) fn chat_source_links(&self, cursor: u64, cx: &Context<Self>) -> Option<AnyElement> {
        let thread = self.selected.as_ref()?;
        let board = self.research.boards.get(thread)?;
        let mut matches = board
            .entries
            .iter()
            .filter(|e| e.history.posts.contains_key(&cursor));
        let entry = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        self.source_links("chat", thread, &entry.question, Some(cursor), cx)
    }

    pub(crate) fn source_links(
        &self,
        origin: &str,
        thread: &str,
        question: &ResearchQuestion,
        handoff: Option<u64>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if question.content.sources.is_empty() {
            return None;
        }
        let l = self.locale;
        let id = &question.question_id;
        let local = &self.research.boards.get(thread)?.local;
        let mut row = v_flex().min_w_0().gap_1().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(l.text(if handoff.is_some() {
                    "research-source-current"
                } else {
                    "research-source-saved"
                })),
        );
        let last = self
            .research
            .resume
            .visit(thread, id)
            .filter(|_| origin == "resume")
            .and_then(|v| v.source.as_ref());
        if last.is_some_and(|r| !question.content.sources.contains(r)) {
            row = row.child(
                div()
                    .id(format!("resume-unlinked-{id}"))
                    .text_sm()
                    .child(l.text("research-source-unlinked")),
            );
        }
        for (i, source) in question.content.sources.iter().enumerate() {
            let review = local
                .reviews
                .iter()
                .find(|r| r.question == *id && r.source == *source)
                .map(|r| r.review.clone());
            let link = Link {
                question: id.clone(),
                handoff,
                source: source.clone(),
                review,
            };
            let thread = thread.to_owned();
            let label = format!("{}   {}", i + 1, caption(l, source));
            let accessible = if last == Some(source) {
                row = row.child(
                    div()
                        .id(format!("resume-last-{id}-{i}"))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(l.text("research-last-passage")),
                );
                format!("{}  ·  {label}", l.text("research-last-passage"))
            } else {
                label.clone()
            };
            row = row.child(
                touch_button(format!("source-{origin}-{id}-{i}"))
                    .outline()
                    .min_w_0()
                    .accessibility_label(accessible)
                    .tooltip(format!(
                        "{} · {} · SHA-256 {}",
                        label,
                        source.source(),
                        source.sha256()
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().link)
                            .child(label),
                    )
                    .on_click(cx.listener(move |client, _, window, cx| {
                        client.source_sheet(
                            thread.clone(),
                            link.question.clone(),
                            Some(link.clone()),
                            window,
                            cx,
                        );
                    })),
            );
        }
        Some(row.into_any_element())
    }
}
