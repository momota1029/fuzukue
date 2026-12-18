use super::super::overview::Overview;
use super::*;
use fuzukue_i18n::Locale;
use fuzukue_rich_document::chat::{reply_parts, ReplyPart};
use fuzukue_server_protocol::research_desk::{Activity, OverviewRow};
use std::collections::BTreeMap;
use unicode_segmentation::UnicodeSegmentation as _;

// Number collisions before clipping so the same distinction follows a chat
// from the menu to the board, the preview and the narrow Home rows.
fn labels(items: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut groups: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (id, name) in items {
        let prefix = name
            .trim()
            .graphemes(true)
            .take(8)
            .collect::<String>()
            .to_lowercase();
        groups.entry(prefix).or_default().push((id, name));
    }
    let mut names = BTreeMap::new();
    for group in groups.into_values() {
        let numbered = group.len() > 1;
        for (i, (id, name)) in group.into_iter().enumerate() {
            names.insert(
                id,
                if numbered {
                    format!("{} · {name}", i + 1)
                } else {
                    name
                },
            );
        }
    }
    names
}

pub(super) fn compact_label(name: &str, limit: usize) -> String {
    // For a numbered title, keep the ordinal and a whole distinguishing
    // suffix (often a project name or linked file) when both fit.
    if name.graphemes(true).take(limit + 1).count() > limit {
        if let Some((number, title)) = name.split_once(" · ") {
            if number.parse::<usize>().is_ok() {
                if let Some((_, suffix)) = title.rsplit_once(" · ") {
                    let hint = format!("{number} · …{suffix}");
                    if hint.graphemes(true).count() <= limit {
                        return hint;
                    }
                }
            }
        }
    }
    let mut parts = name.grapheme_indices(true);
    let head = limit / 2;
    let tail = limit.saturating_sub(head + 1);
    if let (Some((left, _)), Some((right, ch))) = (parts.nth(head), parts.nth_back(tail)) {
        let end = right + ch.len();
        format!("{}…{}", &name[..left], &name[end..])
    } else {
        name.to_owned()
    }
}

// GPUI's truncate() handles width, but still lays out explicit line breaks.
fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn preview_line(text: &str) -> Option<String> {
    // The server's excerpt can end midway through a tag. Skip both whole
    // diagrams and partial blocks, then stop at any inline diagram source.
    let line = reply_parts(text).into_iter().find_map(|part| match part {
        ReplyPart::Markdown(md) => md.trim_start().lines().next(),
        ReplyPart::Diagram(_) | ReplyPart::Raw(_) => None,
    })?;
    let prose = line.split("<fuzukue:").next()?.split("</fuzukue:").next()?;
    let plain = markdown::to_mdast(prose, &markdown::ParseOptions::gfm()).ok()?;
    let preview = single_line(&plain.to_string());
    (!preview.is_empty()).then_some(preview)
}

fn activity_details(a: &Activity, results_only: bool, l: Locale) -> String {
    let mut details = Vec::new();
    let outcome = preview_line(&a.outcome);
    if a.results > 1 || (a.results > 0 && outcome.is_none()) {
        details.push(format!("{} {}", l.text("desk-result-count"), a.results));
    }
    if !results_only && (a.running + a.waiting > 0 || a.status == "failed") {
        details.extend(preview_line(&a.progress));
    }
    details.extend(outcome);
    if details.is_empty() {
        return l.text("research-details").to_owned();
    }
    details.join("  ·  ")
}

#[derive(Copy, Clone)]
enum Filter {
    Chat,
    Paper,
    Destination,
}

impl Client {
    pub(crate) fn desk_chats(&self) -> BTreeMap<String, String> {
        let mut chats = BTreeMap::new();
        for row in &self.research.overview.rows {
            chats.insert(row.thread_id.clone(), row.title.clone());
        }
        for t in &self.threads {
            chats.insert(t.id.clone(), t.title.clone());
        }
        for (id, name) in &mut chats {
            if name.trim().is_empty() || name == id {
                *name = self.locale.text("desk-untitled").into();
            }
        }
        labels(chats)
    }

    fn desk_papers(&self) -> BTreeMap<String, String> {
        let mut papers = BTreeMap::new();
        for row in &self.research.overview.rows {
            for id in &row.sources {
                papers.insert(id.clone(), self.locale.text("desk-paper").to_owned());
            }
        }
        for item in self
            .research
            .history
            .items
            .iter()
            .map(|e| e.resource.clone())
            .chain(self.research.pins.items.iter().cloned())
            .chain(self.tabs.iter().filter_map(Resource::from_tab))
        {
            if let Resource::File { file } = item {
                if let Some(label) = papers.get_mut(&file.id) {
                    let mut parts = crate::files_tab::breadcrumbs(&file.locator.relative_path);
                    if let Some((name, _)) = parts.pop() {
                        // Match the same pinned project boundary as Work in progress.
                        // Never infer a chat or open a document from its display label.
                        let project = parts.iter().rev().find(|(_, path)| {
                            self.research
                                .pins
                                .items
                                .iter()
                                .any(|pin| pin.is_folder_at(&file.locator, path))
                        });
                        *label = match project {
                            Some((folder, _)) => format!("{folder} / {name}"),
                            None => name,
                        };
                    }
                }
            }
        }
        labels(papers)
    }

    fn overview_menu(
        &self,
        kind: Filter,
        items: &BTreeMap<String, String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let o = &self.research.overview;
        let (key, label, picked) = match kind {
            Filter::Chat => ("overview-chat", "desk-all-chats", o.chat.clone()),
            Filter::Paper => ("overview-paper", "desk-all-papers", o.paper.clone()),
            Filter::Destination => (
                "note-chat",
                "desk-choose",
                self.research
                    .notebook
                    .editor
                    .as_ref()
                    .and_then(|e| e.chat.clone()),
            ),
        };
        let empty = self.locale.text(label).to_owned();
        let title = picked
            .as_ref()
            .map(|id| {
                items
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| self.locale.text("editor-comment-unavailable").to_owned())
            })
            .unwrap_or_else(|| empty.clone());
        let mut choices = vec![];
        if !matches!(kind, Filter::Destination) {
            choices.push((None, empty));
        }
        if matches!(kind, Filter::Destination) {
            choices.extend(
                self.threads
                    .iter()
                    .map(|t| (Some(t.id.clone()), items[&t.id].clone())),
            );
        } else {
            choices.extend(items.iter().map(|(k, v)| (Some(k.clone()), v.clone())));
        }
        let client = cx.weak_entity();
        touch_button(key)
            .ghost()
            .min_w_0()
            .w_full()
            .tooltip(title.clone())
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(compact_label(&title, 22)),
                    )
                    .child(Icon::new(IconName::ChevronDown)),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for (id, name) in &choices {
                    let client = client.clone();
                    let id = id.clone();
                    let name = name.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .max_w(px(280.))
                                .min_h(px(44.))
                                .child(div().min_w_0().whitespace_normal().child(name.clone()))
                        })
                        .checked(picked == id)
                        .on_click(move |_, _, cx| {
                            let _ = client.update(cx, |this, cx| {
                                let o = &mut this.research.overview;
                                match kind {
                                    Filter::Chat => {
                                        o.chat = id.clone();
                                        o.page = 0;
                                    }
                                    Filter::Paper => {
                                        o.paper = id.clone();
                                        o.page = 0;
                                    }
                                    Filter::Destination => {
                                        if let Some(editor) = &mut this.research.notebook.editor {
                                            this.local_selection_version += 1;
                                            this.research.notebook.error = None;
                                            editor.chat = id.clone();
                                        }
                                    }
                                }
                                this.research.identity = None;
                                cx.notify();
                            });
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn local_question(&self, chats: &BTreeMap<String, String>, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let book = &self.research.notebook;
        let muted = cx.theme().muted_foreground;
        let mut panel = v_flex().w_full().gap_2();
        if book.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(l.text("research-disk")),
            );
        }
        if let (Some(editor), Some(note)) = (&book.editor, book.note()) {
            let frozen = note.bound.is_some();
            let mut card = v_flex()
                .w_full()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(l.text("desk-local-note")),
                )
                .child(
                    Textarea::new(&editor.input)
                        .aria_label(l.text("research-question"))
                        .disabled(frozen),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .justify_end()
                        .gap_1()
                        .child(
                            touch_button("note-discard")
                                .ghost()
                                .label(l.text("research-discard"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.finish_note(true, w, cx)),
                                ),
                        )
                        .child(
                            touch_button("note-keep")
                                .ghost()
                                .label(l.text("desk-note-done"))
                                .on_click(
                                    cx.listener(|this, _, w, cx| this.finish_note(false, w, cx)),
                                ),
                        ),
                );
            if !note.text.trim().is_empty() {
                if !frozen {
                    card = card.child(
                        h_flex()
                            .w_full()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(self.overview_menu(
                                Filter::Destination,
                                chats,
                                cx,
                            )))
                            .child(
                                touch_button("note-create")
                                    .ghost()
                                    .label(l.text("fuzukue-client-new-thread"))
                                    .disabled(!self.tabs_available() || self.fetching)
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.create_research_thread(w, cx)
                                    })),
                            ),
                    );
                }
                if let Some(chat) = &editor.chat {
                    let id = note.id.clone();
                    let text = note.text.clone();
                    let thread = chat.clone();
                    card = card
                        .child(
                            h_flex()
                                .gap_1()
                                .w_full()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .font_semibold()
                                        .child(self.research_destination(chat)),
                                )
                                .child(self.identity_button("note", chat, cx)),
                        )
                        .children(self.identity_label("note", chat, cx))
                        .child(
                            div()
                                .text_sm()
                                .whitespace_normal()
                                .text_color(muted)
                                .child(l.text("desk-note-help")),
                        )
                        .child(
                            touch_button("note-assign")
                                .primary()
                                .label(l.text("desk-move-note"))
                                .disabled(
                                    book.disk_error || !self.threads.iter().any(|t| &t.id == chat),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.assign_note(&thread, &id, &text, w, cx)
                                })),
                        );
                }
                if let Some(key) = book
                    .error
                    .or(self.list_error.as_ref().map(|_| "research-disconnected"))
                {
                    card = card.child(
                        div()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(l.text(key)),
                    );
                }
            }
            panel = panel.child(card);
        }
        if book.editor.is_none()
            && self.research.overview.chat.is_none()
            && self.research.overview.paper.is_none()
            && !self.research.overview.results
            && !self.research.overview.active_only
        {
            for (i, note) in book.data.notes.iter().enumerate() {
                let id = note.id.clone();
                let card = Card::Note { id: id.clone() };
                if self.research.pins.layout.find(&card).is_some() {
                    continue;
                }
                panel = panel.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .id(format!("note-row-{i}"))
                        .on_drag(
                            Drag::new(self, card.clone(), note.text.clone()),
                            Drag::preview,
                        )
                        .child(
                            touch_button(format!("note-{i}"))
                                .ghost()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .text_color(muted)
                                                .child(l.text("desk-local-note")),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(note.text.clone()),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.edit_note(Some(&id), w, cx)
                                })),
                        )
                        .child(self.move_menu(format!("note-move-{i}"), &note.text, card, cx)),
                );
            }
        }
        panel.into_any_element()
    }

    fn activity_row(
        &self,
        row: &OverviewRow,
        chat: &str,
        narrow: bool,
        i: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let o = &self.research.overview;
        let a = &row.activity;
        let muted = cx.theme().muted_foreground;
        let fresh = o.status() == Connection::Ready;
        let mut statuses = Vec::new();
        if a.running > 0 {
            statuses.push(format!("{} {}", l.text("desk-running"), a.running));
        }
        if a.waiting > 0 {
            statuses.push(format!("{} {}", l.text("desk-waiting"), a.waiting));
        }
        if a.accepted > 0 {
            statuses.push(l.text("research-accepted").to_owned());
        }
        if statuses.is_empty() {
            statuses.push(
                l.text(if a.latest == 0 {
                    "research-saved"
                } else {
                    State::worker(&a.status).label()
                })
                .to_owned(),
            );
        }
        if row.archived {
            statuses.push(l.text("research-archive").to_owned());
        }
        let status = if fresh {
            statuses.join(" · ")
        } else {
            l.text("research-previous").to_owned()
        };
        let thread = row.thread_id.clone();
        let id = row.question_id.clone();
        let chat = compact_label(&single_line(chat), if narrow { 16 } else { 52 });
        let mut title = single_line(&row.text);
        if row.unseen {
            title.insert_str(0, "•  ");
        }
        let card = Card::Question {
            thread: thread.clone(),
            id: id.clone(),
        };
        let line = h_flex()
            .id(format!("overview-row-{i}"))
            .on_drag(
                Drag::new(self, card.clone(), row.text.clone()),
                Drag::preview,
            )
            .w_full()
            .min_w_0()
            .gap_1()
            .px_2()
            .h(px(90.))
            .flex_none()
            .when(i > 0, |r| r.border_t_1().border_color(cx.theme().border))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .id(format!("overview-open-{i}"))
                    .h_full()
                    .justify_center()
                    .overflow_hidden()
                    .gap_1()
                    .py_1()
                    .px_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().muted))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(muted)
                                    .child(chat),
                            )
                            .child(
                                div()
                                    .max_w(relative(0.6))
                                    .truncate()
                                    .text_color(if fresh && (a.running + a.waiting) > 0 {
                                        ink(cx)
                                    } else {
                                        muted
                                    })
                                    .child(status),
                            ),
                    )
                    .child(div().truncate().child(title))
                    .child(
                        div()
                            .text_sm()
                            .truncate()
                            .text_color(muted)
                            .child(activity_details(a, o.results, l)),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open_linked_question(&thread, &id, w, cx)
                    })),
            );
        let mut actions = v_flex().flex_none();
        let mut question_actions = h_flex().justify_end();
        if a.evidence > 0 {
            let chat = row.thread_id.clone();
            let key = row.question_id.clone();
            question_actions = question_actions.child(
                touch_button(format!("overview-evidence-{i}"))
                    .ghost()
                    .text_color(ink(cx))
                    .label(l.text("desk-evidence"))
                    .tooltip(format!("{} · {}", l.text("desk-evidence"), a.evidence))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open_linked_question(&chat, &key, w, cx)
                    })),
            );
        }
        actions = actions.child(question_actions.child(self.move_menu(
            format!("overview-move-{i}"),
            &row.text,
            card,
            cx,
        )));
        if let Some((cursor, result)) = a.last_result.clone() {
            let chat = row.thread_id.clone();
            let id = row.question_id.clone();
            let target = Card::Result {
                thread: chat.clone(),
                id: id.clone(),
                cursor,
                result: result.clone(),
            };
            actions = actions.child(
                h_flex()
                    .id(format!("overview-artifact-{i}"))
                    .on_drag(
                        Drag::new(self, target.clone(), l.text("research-short-result").into()),
                        Drag::preview,
                    )
                    .child(
                        touch_button(format!("overview-result-{i}"))
                            .ghost()
                            .text_color(ink(cx))
                            .label(l.text("research-short-result"))
                            .tooltip(l.text("research-result"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if this.research.active
                                    && !this.research.questions
                                    && this.tabs_available()
                                    && !w.has_marked_text(cx)
                                {
                                    this.research.thread = Some(chat.clone());
                                    this.remember_question(&chat, &id, None, None);
                                    this.open_research_link(
                                        &chat,
                                        cursor,
                                        Some(result.clone()),
                                        w,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(self.move_menu(
                        format!("overview-move-result-{i}"),
                        l.text("research-short-result"),
                        target,
                        cx,
                    )),
            );
        }
        line.child(actions).into_any_element()
    }

    pub(super) fn home_overview(&self, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let o = &self.research.overview;
        let muted = cx.theme().muted_foreground;
        let chats = self.desk_chats();
        let mut panel = v_flex().w_full().gap_1();
        let mut heading = h_flex().w_full().justify_between().gap_1().child(
            div()
                .font_semibold()
                .text_lg()
                .child(l.text("desk-overview")),
        );
        if self.research.notebook.editor.is_none() {
            heading = heading.child(
                touch_button("desk-new-note")
                    .ghost()
                    .text_color(ink(cx))
                    .icon(IconName::Plus)
                    .label(l.text(if narrow {
                        "research-short-new"
                    } else {
                        "research-new"
                    }))
                    .accessibility_label(l.text("research-new"))
                    .on_click(cx.listener(|this, _, w, cx| this.edit_note(None, w, cx))),
            );
        }
        panel = panel.child(heading);
        let book = &self.research.notebook;
        if book.editor.is_some() || !book.data.notes.is_empty() || book.disk_error {
            panel = panel.child(self.local_question(&chats, cx));
        }
        let state = o.status();
        let status = match state {
            Connection::Unsupported => "desk-overview-old",
            Connection::Stale => "research-stale",
            Connection::Disconnected => "research-disconnected",
            Connection::Unknown if o.read.is_some() => "research-updating",
            Connection::Unknown => "research-unknown",
            Connection::Ready => "research-current-status",
        };
        let mut stamp = l.text(status).to_owned();
        if let Some((_, at)) = o.checked.as_ref().filter(|_| state != Connection::Ready) {
            stamp.push_str(&format!(" · {} {at}", l.text("research-checked")));
        }
        let mut controls = h_flex().w_full().min_w_0().gap_1().child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .truncate()
                .text_color(muted)
                .child(stamp),
        );
        controls = controls.child(
            touch_button("overview-refresh")
                .ghost()
                .icon(
                    Icon::default().data(include_bytes!("../../../../assets/icons/rotate-ccw.svg")),
                )
                .tooltip(l.text("desk-retry-overview"))
                .accessibility_label(l.text("desk-retry-overview"))
                .disabled(o.read.is_some() && state == Connection::Unknown)
                .on_click(cx.listener(|this, _, _, cx| this.refresh_overview(cx))),
        );
        if o.rows.is_empty()
            && (state == Connection::Ready || state == Connection::Unknown && o.read.is_some())
            && book.editor.is_none()
            && book.data.notes.is_empty()
            && o.chat.is_none()
            && o.paper.is_none()
        {
            return panel.into_any_element();
        }
        if !o.rows.is_empty() || o.chat.is_some() || o.paper.is_some() {
            // Keep the activity and result filters complete even after placement.
            let automatic = |row: &OverviewRow| {
                o.chat.is_some()
                    || o.paper.is_some()
                    || self
                        .research
                        .pins
                        .layout
                        .find(&Card::Question {
                            thread: row.thread_id.clone(),
                            id: row.question_id.clone(),
                        })
                        .is_none()
            };
            let mut counts = [0usize; 3];
            let mut has_pinned = false;
            for row in o.rows.iter().filter(|r| o.matches_filters(r)) {
                if !row.archived {
                    let unpinned = automatic(row);
                    counts[0] += usize::from(unpinned);
                    has_pinned |= !unpinned;
                }
                counts[1] += usize::from(Overview::active(row));
                counts[2] += usize::from(Overview::has_results(row));
            }
            let mode = if o.results {
                2
            } else if o.active_only {
                1
            } else {
                0
            };
            let mut modes = h_flex().w_full().min_w_0().gap_1();
            for (i, (key, label)) in [
                (
                    "overview-all",
                    if has_pinned {
                        "desk-unpinned"
                    } else {
                        "desk-questions"
                    },
                ),
                ("overview-active", "desk-active"),
                ("overview-results", "desk-results"),
            ]
            .into_iter()
            .enumerate()
            {
                let title = if state == Connection::Ready {
                    format!("{} {}", l.text(label), counts[i])
                } else {
                    l.text(label).to_owned()
                };
                modes = modes.child(
                    touch_button(key)
                        .ghost()
                        .min_w_0()
                        .when(mode == i, |b| {
                            b.bg(ink(cx).opacity(0.10)).text_color(ink(cx))
                        })
                        .child(div().truncate().child(title))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let o = &mut this.research.overview;
                            o.results = i == 2;
                            o.active_only = i == 1;
                            o.page = 0;
                            cx.notify();
                        })),
                );
            }
            panel = panel.child(modes);
            let papers = self.desk_papers();
            let mut filters = h_flex().w_full().min_w_0().gap_1();
            for (kind, items, picked, key) in [
                (Filter::Chat, &chats, &o.chat, "chat"),
                (Filter::Paper, &papers, &o.paper, "paper"),
            ] {
                filters = filters.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(self.overview_menu(kind, items, cx)),
                );
                if let Some(id) = picked {
                    filters = filters.child(self.identity_button(key, id, cx));
                }
            }
            panel = panel
                .child(filters)
                .children(
                    o.chat
                        .as_deref()
                        .and_then(|id| self.identity_label("chat", id, cx)),
                )
                .children(
                    o.paper
                        .as_deref()
                        .and_then(|id| self.identity_label("paper", id, cx)),
                );
            const PAGE: usize = 4;
            let rows: Vec<_> = o
                .rows
                .iter()
                .filter(|r| o.visible(r) && (mode != 0 || automatic(r)))
                .collect();
            let last = rows.len().saturating_sub(1) / PAGE;
            let page = o.page.min(last);
            let mut list = v_flex()
                .w_full()
                .border_1()
                .rounded_lg()
                .border_color(cx.theme().border);
            for (i, row) in rows.iter().skip(page * PAGE).take(PAGE).enumerate() {
                let mut context = chats[&row.thread_id].clone();
                if let Some(source) = o.paper.as_ref().or_else(|| row.sources.first()) {
                    if let Some(file) = papers.get(source) {
                        context.push_str(&format!(" · {file}"));
                        if row.sources.len() > 1 {
                            context.push_str(&format!(" +{}", row.sources.len() - 1));
                        }
                    }
                }
                list = list.child(self.activity_row(row, &context, narrow, i, cx));
            }
            if rows.is_empty() {
                list = list.child(
                    div()
                        .p_3()
                        .text_sm()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(l.text(if mode == 0 && has_pinned {
                            "desk-all-pinned"
                        } else {
                            "desk-none"
                        })),
                );
            }
            panel = panel.child(list);
            if last > 0 {
                panel = panel.child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            touch_button("overview-prev")
                                .ghost()
                                .disabled(page == 0)
                                .label(l.text("desk-earlier"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.research.overview.page = page.saturating_sub(1);
                                    cx.notify();
                                })),
                        )
                        .child(format!("{} / {}", page + 1, last + 1))
                        .child(
                            touch_button("overview-next")
                                .ghost()
                                .disabled(page >= last)
                                .label(l.text("desk-later"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.research.overview.page = page + 1;
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        panel.child(controls).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_question_and_chat_each_take_one_line() {
        let question = "  開花日が早まったのは\r\n\n山の北側？\t南側？  ";
        assert_eq!(
            single_line(question),
            "開花日が早まったのは 山の北側？ 南側？"
        );
        assert_eq!(
            single_line("21 · 新しい\u{2028}チャット"),
            "21 · 新しい チャット"
        );
    }

    #[test]
    fn reply_preview_keeps_the_first_line_of_prose_and_leaves_the_source_intact() {
        let reply = "\r\n  うん、**このチャット**で開発できるよ。\r\n\r\n続きの説明\n\n\
                     ### 普段の流れ\n\n<fuzukue:mechanism title=\"開発\">\n<fuzukue:node id=\"chat";
        let activity = Activity {
            outcome: reply.into(),
            ..Default::default()
        };
        assert_eq!(
            activity_details(&activity, false, Locale::JAPANESE),
            "うん、このチャットで開発できるよ。"
        );
        assert_eq!(activity.outcome, reply);
    }

    #[test]
    fn diagram_only_outcomes_keep_result_counts_or_fall_back_to_details() {
        let mut activity = Activity {
            outcome: "<fuzukue:mechanism>\n<fuzukue:node id=\"first\"/>\n</fuzukue:mechanism>"
                .into(),
            ..Default::default()
        };
        let l = Locale::JAPANESE;
        assert_eq!(
            activity_details(&activity, false, l),
            l.text("research-details")
        );
        activity.outcome.push_str("\n\n**続き**を読む");
        assert_eq!(activity_details(&activity, false, l), "続きを読む");
        activity.results = 1;
        activity.outcome = "<fuzukue:mechanism title=\"途中".into();
        assert_eq!(activity_details(&activity, true, l), "成果 1");
    }

    #[test]
    fn progress_and_outcome_stay_separate_and_results_hide_progress() {
        let activity = Activity {
            running: 1,
            progress: "### [記録](file.md) を照合中\n\n次の手順".into(),
            outcome: "北側は4日早い。 <fuzukue:mechanism title=\"比較\">".into(),
            results: 2,
            ..Default::default()
        };
        let l = Locale::JAPANESE;
        assert_eq!(
            activity_details(&activity, false, l),
            "成果 2  ·  記録 を照合中  ·  北側は4日早い。"
        );
        assert_eq!(
            activity_details(&activity, true, l),
            "成果 2  ·  北側は4日早い。"
        );
    }

    #[test]
    fn similar_titles_keep_the_project_suffix_on_narrow_rows() {
        let names = labels(BTreeMap::from([
            ("dev".into(), "Verification review · Yulang".into()),
            ("paper".into(), "Verification review · mm-CLT".into()),
        ]));
        let dev = compact_label(&names["dev"], 16);
        let paper = compact_label(&names["paper"], 16);
        assert!(dev.starts_with("1 · ") && dev.ends_with("Yulang"));
        assert!(paper.starts_with("2 · ") && paper.ends_with("mm-CLT"));
        assert_eq!(compact_label("開発👩‍💻", 3), "開発👩‍💻");
        assert_eq!(
            compact_label("2 · Verification review · mm-CLT · mm-CLT.tex", 16),
            "2 · …mm-CLT.tex"
        );
    }

    #[test]
    fn equal_titles_are_numbered_by_identity_and_keep_ids_private() {
        let names = labels(BTreeMap::from([
            ("secret-b".into(), "Book".into()),
            ("secret-a".into(), "Book".into()),
        ]));
        assert_eq!(names["secret-a"], "1 · Book");
        assert_eq!(names["secret-b"], "2 · Book");
    }
}
