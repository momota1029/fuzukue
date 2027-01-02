//! An unpaginated editor for Yumark manuscripts. Only the complete .yu goes
//! through Desk's ordinary autosave, merge, chat, and Save As paths.
use super::*;
use crate::markdown_editor::{markdown_projection, Style};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use ropey::{extra::esoterica::ropes_are_instances, Rope};
use std::{cell::RefCell, rc::Rc};

mod insert;
pub(super) mod syntax;
#[cfg(test)]
mod tests;
use syntax::Header;
pub(super) use syntax::{inside_code_fence, paper_headings};

pub(super) fn is_article(source: &str) -> bool {
    Header::detect(source).is_some()
}

pub(crate) struct Article {
    body: Input,
    header: Header,
    // The exact edition from which the body's byte offset was derived.
    source: Rope,
    full: bool,
    needs_marker: bool,
    save_as_after: Option<Instant>,
}

fn template() -> String {
    include_str!("../blog.yu")
        .replace(
            "YYYY-MM-DD",
            &chrono::Local::now().format("%Y-%m-%d").to_string(),
        )
        .replace("ARTICLE_TITLE", tr!("v3-article-title"))
}

fn editor(w: &mut Window, cx: &mut Cx) -> Input {
    let body = cx.new(|cx| {
        let mut state = EditorState::new(w, cx)
            .soft_wrap(true)
            .line_number(false)
            .folding(false)
            .indent_guides(false)
            .placeholder(tr!("v3-article-placeholder"));
        state.set_editing_rules(indent::rules());
        let cache = RefCell::new(syntax::MarkupCache::default());
        state.set_source_span_provider(
            Rc::new(move |rope, viewport, w, cx| {
                let mut spans = cache.borrow_mut().for_view(rope, viewport.revision);
                let headings = spans
                    .styles
                    .iter()
                    .filter_map(|(span, style)| {
                        matches!(style, Style::Heading(_)).then_some(span.clone())
                    })
                    .collect::<Vec<_>>();
                let code = spans
                    .styles
                    .extract_if(.., |(_, style)| *style == Style::InlineCode)
                    .map(|(range, _)| range)
                    .collect();
                let mut display = markdown_projection(
                    spans,
                    gpui_kit::font(cx.theme().mono_font_family.clone()),
                    w,
                    cx,
                );
                for range in headings {
                    display.styles.push((
                        range,
                        gpui_kit::HighlightStyle {
                            color: Some(rgb(GREEN).into()),
                            ..Default::default()
                        },
                    ));
                }
                display.inline_code = code;
                display
            }),
            cx,
        );
        state
    });
    cx.subscribe_in(&body, w, |s, input, event: &InputEvent, w, cx| {
        if matches!(event, InputEvent::Change) {
            s.edit_body(&input, w, cx);
        }
    })
    .detach();
    body
}

impl Article {
    pub(crate) fn journal(&self) -> bool {
        self.header.journal
    }

    fn start(&self) -> Option<usize> {
        self.header
            .start
            .or_else(|| (!self.needs_marker).then_some(0))
    }

    fn refresh(&mut self, source: &Input, w: &mut Window, cx: &mut Cx) {
        let raw = source.read(cx).text();
        if ropes_are_instances(&self.source, raw) {
            return;
        }
        self.source = raw.clone();
        self.header = Header::read(&raw.to_string(), Some(self.body.read(cx).text()));
        self.needs_marker |= self.header.start.is_some() || self.header.blog;
        if let Some(at) = self.start() {
            sync::rebase(&self.body, &self.source.slice(at..).to_string(), w, cx);
        } else {
            // A damaged preamble is editable, but never part of Select All in
            // the body. The writer can return after repairing the marker.
            self.full = true;
        }
    }

    fn selection(&self, cx: &Cx) -> (std::ops::Range<usize>, bool) {
        let at = self.start().unwrap_or_default();
        let input = self.body.read(cx);
        let range = input.selected_range();
        (
            at + range.start..at + range.end,
            input.is_selection_reversed(),
        )
    }
}

impl Desk {
    pub(super) fn new_article(&mut self, w: &mut Window, cx: &mut Cx) {
        self.create_at(
            self.draft_server(cx),
            sync::Operation::CreateDraft {
                slides: false,
                source: template(),
                app: "studio".into(),
            },
            w,
            cx,
        );
    }

    // Opening a journal child as a standalone paper would raise an error
    // about the parent module's definitions. Decide once per open, never
    // change the surface under the caret while editing the preamble.
    pub(crate) fn sync_article(&mut self, opening: bool, w: &mut Window, cx: &mut Cx) {
        if let Some(article) = &mut self.article {
            if !article.full {
                article.refresh(&self.source, w, cx);
                if article.full {
                    // An external edit removed the delimiter. Transfer focus
                    // out of the now unmounted body and explain how to return.
                    self.show_body(w, cx);
                }
            }
        } else if opening
            && self.tab_app() == "studio"
            && !is_dialogue(&self.file)
            && !self.tex.paired
        {
            if let Some(header) = Header::detect(&self.base) {
                self.enter_article(header, w, cx);
            }
        }
    }

    pub(super) fn write_body(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.known.source.is_empty() || w.has_marked_text(cx) || self.paper.read(cx).composing()
        {
            return;
        }
        if self.article.is_none() {
            let header = Header::read(&text(&self.source, cx), None);
            self.enter_article(header, w, cx);
        } else {
            self.show_body(w, cx);
        }
    }

    fn enter_article(&mut self, header: Header, w: &mut Window, cx: &mut Cx) {
        self.source_jump = None;
        self.layout_error = None;
        self.insert_open = false;
        self.page = 0;
        self.pages = 0;
        self.invalidate();
        self.paper.update(cx, |p, cx| p.clear(w, cx));
        // The placeholder editor may still be read-only from before the
        // first snapshot. It is not mounted while the body is visible.
        self.source.update(cx, |s, cx| s.set_readonly(false, cx));
        let body = editor(w, cx);
        let source = self.source.read(cx).text().clone();
        let needs_marker = header.start.is_some() || header.blog;
        let at = header.start.unwrap_or_default();
        if !needs_marker || header.start.is_some() {
            replace(&body, &source.slice(at..).to_string(), w, cx);
        }
        self.article = Some(Article {
            body,
            header,
            source,
            full: true,
            needs_marker,
            save_as_after: None,
        });
        self.show_body(w, cx);
    }

    fn show_body(&mut self, w: &mut Window, cx: &mut Cx) {
        let focus = self.foreground && !self.special() && !self.dialogue() && self.rename.is_none();
        let Some(article) = &mut self.article else {
            return;
        };
        article.refresh(&self.source, w, cx);
        let Some(at) = article.start() else {
            self.status = tr!("v3-article-marker").into();
            if focus {
                self.source.update(cx, |input, cx| input.focus(w, cx));
            }
            return;
        };
        if self.status == tr!("v3-article-marker") {
            self.status.clear();
        }
        let source = self.source.read(cx);
        let selection = source.selected_range();
        let reversed = source.is_selection_reversed();
        article.body.update(cx, |body, cx| {
            if article.full && selection.start >= at {
                body.set_selected_range_with_direction(
                    selection.start - at..selection.end - at,
                    reversed,
                    cx,
                );
            }
            if focus {
                body.focus(w, cx);
            }
        });
        article.full = false;
        cx.notify();
    }

    fn edit_body(&mut self, body: &Input, w: &mut Window, cx: &mut Cx) {
        let Some(article) = &mut self.article else {
            return;
        };
        if article.full || &article.body != body || !self.conflicts.is_empty() {
            return;
        }
        if !ropes_are_instances(&article.source, self.source.read(cx).text()) {
            // A queued change from an older projection must never apply its
            // byte offsets to a different edition of the preamble.
            self.sync_article(false, w, cx);
            return;
        }
        // Only commit finished input. In particular, a preedit neither
        // changes the hidden prefix nor creates a separate undo transaction.
        let Some(at) = article.start() else { return };
        let old = article.source.slice(at..).to_string();
        let new = text(body, cx);
        let Some((before, after)) = paper::difference(&old, &new, body.read(cx).cursor()) else {
            return;
        };
        let (selection, reversed) = article.selection(cx);
        self.source.update(cx, |source, cx| {
            source.replace_range_atomically(at + before.start..at + before.end, &new[after], w, cx);
            source.set_selected_range_with_direction(selection, reversed, cx);
            article.source = source.text().clone();
        });
    }

    fn article_source(&mut self, title: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        let Some(article) = &mut self.article else {
            return;
        };
        if !article.full {
            let (range, reversed) =
                if let Some((_, range)) = article.header.title.as_ref().filter(|_| title) {
                    (range.clone(), false)
                } else {
                    article.selection(cx)
                };
            self.source.update(cx, |s, cx| {
                s.set_selected_range_with_direction(range, reversed, cx)
            });
            article.full = true;
        }
        self.source.update(cx, |s, cx| s.focus(w, cx));
        cx.notify();
    }

    fn leave_article(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) {
            return;
        }
        self.article_source(false, w, cx);
        self.article = None;
        self.invalidate();
        self.set_panes(Panes::Paper, w, cx);
    }

    pub(super) fn save_article_as(&mut self, w: &mut Window, cx: &mut Cx) {
        // Naming a draft moves the saved revision on the server. Ctrl+S can
        // arrive during the debounce period, even on the very first edit.
        if self.online && (self.dirty(cx) || self.unconfirmed.is_some()) {
            if let Some(article) = &mut self.article {
                article.save_as_after = Some(self.editing);
                self.next_sync = Instant::now();
            }
        } else {
            self.choose_manuscript(true, w, cx);
        }
    }

    pub(crate) fn poll_article_save(&mut self, marked: bool, w: &mut Window, cx: &mut Cx) -> bool {
        let Some(edit) = self.article.as_ref().and_then(|a| a.save_as_after) else {
            return false;
        };
        let current = self.editing == edit
            && !marked
            && self.online
            && self.foreground
            && !self.special()
            && !self.dialogue()
            && self.rename.is_none()
            && !self.exporting
            && self.tabs.close_after_save.is_none()
            && !w.has_active_dialog(cx);
        if current && (self.dirty(cx) || self.unconfirmed.is_some()) {
            return true;
        }
        if let Some(article) = &mut self.article {
            article.save_as_after = None;
        }
        if current {
            self.choose_manuscript(true, w, cx);
        }
        false
    }

    pub(super) fn article_tools(&self, article: &Article, bar: Div, cx: &Cx) -> Div {
        bar.when(!article.full, |bar| bar.child(article.insert_menu(cx)))
            .child(symbol(
                "save-manuscript",
                tr!("v3-save-as"),
                icon!("v3-save"),
                false,
                cx,
                Self::save_article_as,
            ))
            .child(btn(
                "article-body",
                tr!("v3-article-body"),
                !article.full,
                cx,
                Self::write_body,
            ))
            .child(btn(
                "article-source",
                tr!("v3-full"),
                article.full,
                cx,
                |s, w, cx| s.article_source(false, w, cx),
            ))
            .when(!article.journal(), |bar| {
                bar.child(symbol(
                    "article-paper",
                    tr!("v3-show-paper"),
                    icon!("file-text"),
                    false,
                    cx,
                    Self::leave_article,
                ))
            })
    }

    pub(super) fn article_document(&self, article: &Article, cx: &Cx) -> AnyElement {
        if article.full {
            return Editor::new(&self.source)
                .aria_label("Yumark")
                .bordered(false)
                .font_family(self.appearance.code_family())
                .w_full()
                .h(relative(1.))
                .into_any_element();
        }
        let header = &article.header;
        let title = header
            .title
            .as_ref()
            .map(|(s, _)| s.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Yumark");
        let count = article.body.read(cx).text().len_chars();
        let heading = v_flex()
            .w_full()
            .flex_none()
            .px_2()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .when(header.blog, |row| {
                        row.child(
                            label(tr!("v3-article"))
                                .text_color(rgb(GREEN))
                                .font_semibold(),
                        )
                    })
                    .when_some(header.date.clone(), |row, date| row.child(label(date)))
                    .when_some(header.draft, |row, draft| {
                        row.child(
                            label(if draft {
                                tr!("v3-article-draft")
                            } else {
                                tr!("v3-article-public")
                            })
                            .py(px(2.))
                            .px_2()
                            .rounded_md()
                            .bg(rgb(if draft { SOFT } else { 0xfff4dc }))
                            .text_color(rgb(if draft {
                                GREEN
                            } else {
                                0x883f1d
                            })),
                        )
                    })
                    .child(div().flex_1())
                    .child(label(tr!("v3-article-count", count = count))),
            )
            .child(
                div()
                    .id("article-title")
                    .w_full()
                    .truncate()
                    .cursor_pointer()
                    .font_semibold()
                    .text_size(px(23.))
                    .text_color(rgb(INK))
                    .hover(|d| d.text_color(rgb(GREEN)))
                    .child(title.to_owned())
                    .on_click(cx.listener(|s, _, w, cx| s.article_source(true, w, cx))),
            )
            .child(line());
        v_flex()
            .size_full()
            .items_center()
            .min_h_0()
            .bg(rgb(PAPER))
            .child(
                v_flex()
                    .size_full()
                    .min_h_0()
                    .min_w_0()
                    .max_w(px(810.))
                    .px_6()
                    .py_5()
                    .gap_3()
                    .child(heading)
                    .child(
                        div().flex_1().w_full().min_h_0().child(
                            Editor::new(&article.body)
                                .aria_label(tr!("v3-article-body"))
                                .font_family(cx.theme().font_family.clone())
                                .text_size(px(17.))
                                .line_height(relative(1.8))
                                .w_full()
                                .h(relative(1.))
                                .appearance(false)
                                .text_color(rgb(INK)),
                        ),
                    ),
            )
            .into_any_element()
    }
}
