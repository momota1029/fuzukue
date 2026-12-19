//! Citation search for the saved root. The target may be a SudaRe input segment.
use super::*;
use crate::wire;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{CitationMatch, Request, Response};
use gpui_kit::{
    component::{
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    WeakEntity,
};
use std::{net::SocketAddr, time::Duration};

mod diagnostics;
mod insertion;
mod locations;
use insertion::Target;

struct Picker {
    owner: WeakEntity<Viewer>,
    document: String,
    address: SocketAddr,
    locale: Locale,
    target: Target,
    snapshot: (String, usize),
    input: Entity<InputState>,
    search: Option<Task<()>>,
    matches: Vec<CitationMatch>,
    locations: bool,
    scroll: ScrollHandle,
    selected: usize,
    initial: usize,
    error: Option<&'static str>,
}

impl Viewer {
    pub(super) fn insert_citation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.citation_query(None, 0, window, cx);
    }

    pub(super) fn request_citation_check(&mut self, cx: &mut Context<Self>) -> bool {
        if Target::active(self).is_none() || self.source_is_dirty(cx) {
            return false;
        }
        self.check_on_open(cx);
        true
    }

    pub(super) fn citation_query(
        &mut self,
        query: Option<&str>,
        initial: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = Target::active(self) else {
            return;
        };
        if window.has_active_dialog(cx) || window.has_marked_text(cx) || self.tex_composing(cx) {
            return;
        }
        self.check_on_open(cx);
        let Some(remote) = &self.remote else { return };
        let owner = cx.weak_entity();
        let locale = remote.locale;
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("citations-query")));
        if let Some(query) = query {
            input.update(cx, |input, cx| {
                input.set_value(query.to_owned(), window, cx)
            });
        }
        let picker = cx.new(|cx| {
            cx.subscribe(&input, |this: &mut Picker, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search(cx);
                }
            })
            .detach();
            let handle = cx.weak_entity();
            let keys = cx.intercept_keystrokes(move |event, window, cx| {
                let key = event.keystroke.key.as_str();
                if matches!(key, "up" | "down" | "enter" | "escape") {
                    let _ = handle.update(cx, |picker, cx| {
                        if picker.input.read(cx).focus_handle(cx).is_focused(window)
                            && !crate::composing(&picker.input, window, cx)
                        {
                            picker.key(key, window, cx);
                        }
                    });
                }
            });
            cx.on_release(move |_, _| drop(keys)).detach();
            let mut picker = Picker {
                owner,
                document: remote.file.id.clone(),
                address: remote.address,
                locale,
                snapshot: target.snapshot(cx),
                target,
                input: input.clone(),
                search: None,
                matches: Vec::new(),
                locations: remote.writing.citation_locations,
                scroll: ScrollHandle::new(),
                selected: 0,
                initial,
                error: None,
            };
            picker.search(cx);
            picker
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .close_button(false)
                .title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-insert-citation"),
                    locale.text("fuzukue-client-close"),
                ))
                .w(px(660.))
                .on_ok(|_, _, _| false)
                .child(picker.clone())
        });
        input.read(cx).focus_handle(cx).focus(window, cx);
    }
}

impl Picker {
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        let document = self.document.clone();
        let address = self.address;
        let initial=std::mem::take(&mut self.initial);
        self.matches.clear();
        self.error = None;
        self.selected = 0;
        self.scroll.set_offset(Point::default());
        // Dropping the previous task cancels both its debounce and any outstanding read.
        self.search = Some(cx.spawn(async move |picker, cx| {
            if !query.is_empty() {
                smol::Timer::after(Duration::from_millis(120)).await;
            }
            let request = Request::SearchCitations {
                document,
                query,
                limit: 60,
            };
            let response = wire::command(address, &request).await;
            let _ = picker.update(cx, |this, cx| {
                this.search = None;
                match response {
                    Ok(Response::CitationMatches { matches }) => {
                        this.selected=initial;
                        if initial>0 && initial>=matches.len() {
                            this.error=Some(this.locale.text("citations-failed"));
                            this.selected=0;
                        } else {
                            this.matches=matches;
                            this.scroll.scroll_to_item(initial);
                        }
                    }
                    Ok(Response::Error { code, .. }) if code == "unsupported_capability" => {
                        this.error = Some(this.locale.text("citations-unsupported"))
                    }
                    _ => this.error = Some(this.locale.text("citations-failed")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_locations(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.matches.get(index) else {
            return;
        };
        let Some(view) = self.owner.upgrade() else {
            return;
        };
        window.close_dialog(cx);
        view.update(cx, |v, cx| {
            if v.remote
                .as_ref()
                .is_some_and(|r| r.file.id == self.document && r.address == self.address)
            {
                v.open_citation_locations(
                    item.key.clone(),
                    Some(item.bib_file.clone()),
                    window,
                    cx,
                );
            }
        });
    }

    fn accept(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.matches.get(index) else {
            return;
        };
        let Some(view) = self.owner.upgrade() else {
            window.close_dialog(cx);
            return;
        };
        let viewer = view.read(cx);
        let valid = viewer
            .remote
            .as_ref()
            .is_some_and(|remote| remote.file.id == self.document)
            && Target::active(viewer).as_ref() == Some(&self.target);
        if !valid || !self.target.insert(&self.snapshot, &item.key, window, cx) {
            self.error = Some(self.locale.text("citations-changed"));
            self.matches.clear();
            cx.notify();
            return;
        }
        window.close_dialog(cx);
        if let Some(focus) = view.read(cx).edit_focus(cx) {
            focus.focus(window, cx);
        }
    }

    fn key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.matches.len();
        match key {
            "escape" => window.close_dialog(cx),
            "enter" => self.accept(self.selected, window, cx),
            "down" | "up" if count > 0 => {
                self.selected = if key == "up" {
                    (self.selected + count - 1) % count
                } else {
                    (self.selected + 1) % count
                };
                self.scroll.scroll_to_item(self.selected);
                cx.notify();
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hover = theme.muted;
        let status = self.error.or_else(|| {
            if self.search.is_some() {
                Some(self.locale.text("citations-searching"))
            } else if self.matches.is_empty() {
                Some(self.locale.text("citations-empty"))
            } else {
                None
            }
        });
        let query = self.locale.text("citations-query");
        let issues = self
            .owner
            .upgrade()
            .map(|view| view.read(cx).citation_lines(view.entity_id(), cx))
            .unwrap_or_default();
        let reserved = if issues.is_empty() { 225. } else { 365. };
        let height = (window.viewport_size().height - px(reserved)).clamp(px(120.), px(340.));
        v_flex()
            .id("citation-picker")
            .gap_2()
            .min_w_0()
            .child(
                Input::new(&self.input)
                    .id("citation-query")
                    .aria_label(query)
                    .h(crate::sizes::CONTROL_HEIGHT),
            )
            .when_some(status, |body, text| {
                body.child(div().p_3().text_sm().text_color(muted).child(text))
            })
            .child(
                v_flex()
                    .id("citation-results")
                    .max_h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(self.matches.iter().enumerate().map(|(index, hit)| {
                        let selected = index == self.selected;
                        let usage = hit.usage.filter(|_| self.locations);
                        let metadata = [
                            hit.authors.join(", "),
                            hit.year.clone().unwrap_or_default(),
                            hit.bib_file.clone(),
                        ]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                        let mut notes = Vec::new();
                        if let Some(usage) = usage {
                            if usage.ambiguous {
                                notes.push(self.locale.text("citations-ambiguous"));
                            }
                            if usage.listed {
                                notes.push(self.locale.text("citations-listed"));
                            }
                            if !usage.declared {
                                notes.push(self.locale.text("citations-external"));
                            }
                        }
                        let entry = v_flex()
                            .id(format!("citation-result-{index}"))
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .gap_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(move |row| row.bg(hover))
                            .when(selected, |row| row.bg(theme.accent))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_semibold()
                                            .text_color(theme.link)
                                            .truncate()
                                            .child(hit.key.clone()),
                                    )
                                    .when_some(hit.title.clone(), |row, title| {
                                        row.child(div().flex_1().truncate().child(title))
                                    }),
                            )
                            .child(div().text_sm().truncate().text_color(muted).child(metadata))
                            .when(!notes.is_empty(), |row| {
                                row.child(
                                    div().text_xs().text_color(muted).child(notes.join("  ·  ")),
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.accept(index, window, cx)
                            }));
                        h_flex()
                            .min_w_0()
                            .flex_none()
                            .gap_2()
                            .child(entry)
                            .when_some(usage, |row, usage| {
                                let label = format!(
                                    "{} {}",
                                    self.locale.text("citations-count"),
                                    usage.count
                                );
                                row.child(
                                    touch_button(format!("citation-count-{index}"))
                                        .outline()
                                        .label(label)
                                        .disabled(!usage.declared)
                                        .tooltip(self.locale.text("citations-show"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.show_locations(index, window, cx)
                                        })),
                                )
                            })
                    })),
            )
            .when(!issues.is_empty(), |body| {
                body.child(
                    v_flex()
                        .id("citation-diagnostics")
                        .max_h(px(140.))
                        .overflow_y_scroll()
                        .text_sm()
                        .gap_1()
                        .child(
                            div()
                                .font_semibold()
                                .child(self.locale.text("citations-saved")),
                        )
                        .children(issues.iter().cloned().map(|line| div().child(line))),
                )
            })
            .child(div().text_xs().text_color(muted).child(format!(
                "{}     {}",
                self.locale.text("citations-hint"),
                if cfg!(target_os = "macos") {
                    "⌘⇧K"
                } else {
                    "Ctrl+Shift+K"
                }
            )))
    }
}
