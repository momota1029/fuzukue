use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{
    negotiation, EditorTab, Event, EventBody, Request, Response, Thread, ThreadPage,
};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        Sizable as _,
    },
    prelude::*,
    px, AnyElement, Context, FollowMode, Window,
};

use super::{wire, work_pane::WorkSelection, Client, RightArea, Transcript};

pub(super) struct PagedHistory {
    thread: Thread,
    before: u64,
    context: BTreeMap<u64, Event>,
}

impl PagedHistory {
    pub(super) fn push(&mut self, event: Event) {
        self.thread.events.push(event);
    }

    pub(super) fn update_state(&mut self, transcript: &Transcript) {
        self.thread.active = transcript.active;
        self.thread.pending.clone_from(&transcript.pending);
        self.thread.permission_mode = transcript.permission_mode;
    }

    fn prepend(&mut self, page: ThreadPage) {
        let first = page
            .thread
            .events
            .first()
            .expect("nonempty older page")
            .cursor;
        self.thread.events.splice(..0, page.thread.events);
        self.context.extend(
            page.worker_context
                .into_iter()
                .map(|event| (event.cursor, event)),
        );
        self.context.retain(|cursor, _| *cursor < first);
        if let Some(before) = page.older {
            self.before = before;
        }
    }
}

pub(super) async fn read_page(
    stream: &mut wire::Connection,
    id: &str,
    before: Option<u64>,
    pending_request: Option<String>,
) -> Result<ThreadPage> {
    let response = stream
        .exchange(&Request::GetThreadPage {
            thread_id: id.into(),
            before,
            pending_request,
        })
        .await?;
    let Response::ThreadPage { page } = response else {
        return Err(super::unexpected(response));
    };
    let first = page.thread.events.first().map(|event| event.cursor);
    let last = page.thread.events.last().map(|event| event.cursor);
    ensure!(
        page.thread.id == id
            && first.is_none_or(|cursor| cursor > 0)
            && page.older.is_none_or(|cursor| first == Some(cursor))
            && before.is_none_or(|upper| last.is_some_and(|last| last < upper))
            && page
                .thread
                .events
                .windows(2)
                .all(|pair| pair[0].cursor < pair[1].cursor)
            && page
                .worker_context
                .windows(2)
                .all(|pair| pair[0].cursor < pair[1].cursor)
            && page.worker_context.iter().all(|event| {
                first.is_some_and(|cursor| event.cursor > 0 && event.cursor < cursor)
                    && matches!(event.body, EventBody::WorkerPrompt { .. })
            }),
        "Invalid fuzukue-server history page",
    );
    Ok(page)
}

async fn read_prefix(stream: &mut wire::Connection, id: &str, before: u64) -> Result<ThreadPage> {
    ensure!(
        stream.supports(negotiation::DOCUMENT_EVENTS) == Some(true),
        "The server's document events capability changed",
    );
    let response = stream
        .exchange(&Request::GetThreadWithDocumentEvents {
            thread_id: id.into(),
        })
        .await?;
    let Response::Thread { mut thread } = response else {
        return Err(super::unexpected(response));
    };
    ensure!(
        thread.id == id,
        "Received history for a different conversation"
    );
    let end = thread.events.partition_point(|event| event.cursor < before);
    ensure!(
        end > 0
            && thread
                .events
                .get(end)
                .is_some_and(|event| event.cursor == before),
        "The conversation changed while loading history"
    );
    // The live stream owns the suffix and all current metadata.
    thread.events.truncate(end);
    Ok(ThreadPage {
        thread,
        older: None,
        worker_context: Vec::new(),
        unopened_documents: Vec::new(),
        confirmed_post: None,
    })
}

impl Client {
    pub(super) fn reset_history_pages(&mut self) {
        self.paged_history = None;
        self.history_page_task = None;
        self.history_page_error = None;
    }

    pub(super) fn install_history_page(
        &mut self,
        opening: &EditorTab,
        page: ThreadPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_history_pages();
        if let Some(request) = &page.confirmed_post {
            self.confirm_post(&page.thread.id, request, window, cx);
        }
        self.pending_created_tabs.extend(
            page.unopened_documents
                .into_iter()
                .map(|cursor| (opening.clone(), page.thread.id.clone(), cursor)),
        );
        self.display_snapshot(opening, &page.thread, &page.worker_context, window, cx);
        if let Some(before) = page.older {
            self.paged_history = Some(PagedHistory {
                thread: page.thread,
                before,
                context: page
                    .worker_context
                    .into_iter()
                    .map(|event| (event.cursor, event))
                    .collect(),
            });
            if self.right_area_needs_history() {
                let view = cx.weak_entity();
                let opening = opening.clone();
                window.on_next_frame(move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if this.selected_opening.as_ref() == Some(&opening) {
                            this.load_history_for_right_area(cx);
                        }
                    });
                });
            }
        }
    }

    pub(super) fn load_history_for_right_area(&mut self, cx: &mut Context<Self>) {
        if self.right_area_needs_history() {
            self.load_older_history(true, cx);
        }
    }

    fn right_area_needs_history(&self) -> bool {
        matches!(
            self.right_area,
            Some(RightArea::History | RightArea::Inbox | RightArea::Progress)
        )
    }

    pub(super) fn load_older_history(&mut self, entire_prefix: bool, cx: &mut Context<Self>) {
        if self.history_page_task.is_some() {
            return;
        }
        let (Some(history), Some(opening)) = (&self.paged_history, &self.selected_opening) else {
            return;
        };
        let before = history.before;
        let id = history.thread.id.clone();
        let opening = opening.clone();
        let address = self.address;
        self.history_page_error = None;
        let entire_prefix = entire_prefix || self.right_area_needs_history();
        self.history_page_task = Some(cx.spawn(async move |view, cx| {
            let result = async {
                let mut stream = wire::Connection::connect(address).await?;
                if entire_prefix {
                    read_prefix(&mut stream, &id, before).await
                } else {
                    read_page(&mut stream, &id, Some(before), None).await
                }
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.selected_opening.as_ref() != Some(&opening)
                    || this
                        .paged_history
                        .as_ref()
                        .is_none_or(|history| history.before != before)
                {
                    return;
                }
                this.history_page_task = None;
                match result {
                    Ok(page) => {
                        this.prepend_history(page, cx);
                        if !entire_prefix {
                            this.load_history_for_right_area(cx);
                        }
                    }
                    Err(error) => this.history_page_error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn prepend_history(&mut self, page: ThreadPage, cx: &mut Context<Self>) {
        let history = self.paged_history.as_mut().expect("pending history page");
        let is_complete = page.older.is_none();
        history.prepend(page);
        let context: Vec<_> = history.context.values().cloned().collect();
        let transcript =
            Transcript::from_history_with_context(&history.thread, &context, self.locale);
        if is_complete {
            self.paged_history = None;
        }

        let previous = self.transcript.as_ref().expect("loaded transcript");
        if let Some(WorkSelection::Detail(index)) = self.work_selection {
            let cursor = previous.work_detail_cursors.get(index);
            self.work_selection = cursor.and_then(|cursor| {
                transcript
                    .work_detail_cursors
                    .binary_search(cursor)
                    .ok()
                    .map(WorkSelection::Detail)
            });
        }
        let added = transcript
            .lines
            .len()
            .checked_sub(previous.lines.len())
            .filter(|&added| {
                previous
                    .lines
                    .iter()
                    .zip(&transcript.lines[added..])
                    .enumerate()
                    .all(|(index, (old, new))| {
                        old.cursor == new.cursor
                            && old.text == new.text
                            && previous.hidden_replies.contains(&index)
                                == transcript.hidden_replies.contains(&(index + added))
                    })
            });
        if let Some(added) = added {
            // The list shifts its anchor by the inserted rows and keeps measured heights.
            self.scroll
                .splice_with_height_estimates(0..0, std::iter::repeat_n(px(72.), added));
        } else {
            // Replaying an older worker event can move a later status row to its first occurrence.
            let following = self.scroll.is_following_tail();
            let mut offset = self.scroll.logical_scroll_top();
            let anchor = previous.lines.get(offset.item_ix).map(|line| line.cursor);
            self.scroll
                .reset_with_uniform_height(transcript.lines.len(), px(72.));
            self.scroll.set_follow_mode(FollowMode::Tail);
            if let Some(cursor) = anchor.filter(|_| !following) {
                offset.item_ix = transcript
                    .lines
                    .partition_point(|line| line.cursor < cursor);
                self.scroll.scroll_to(offset);
            }
        }
        self.transcript = Some(transcript);
        self.history.reset_edits();
        self.load_transcript_images(0, cx);
    }

    pub(super) fn older_history_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.paged_history.as_ref()?;
        let loading = self.history_page_task.is_some();
        let key = if loading {
            "fuzukue-client-loading-older-history"
        } else if self.history_page_error.is_some() {
            "fuzukue-client-retry-older-history"
        } else {
            "fuzukue-client-load-older-history"
        };
        let mut button = Button::new("load-older-history")
            .ghost()
            .xsmall()
            .label(self.locale.text(key))
            .disabled(loading)
            .on_click(cx.listener(|this, _, _, cx| this.load_older_history(false, cx)));
        if let Some(error) = &self.history_page_error {
            button = button.tooltip(error.clone());
        }
        Some(button.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_i18n::Locale;
    use fuzukue_server_protocol::{Pending, PermissionMode};

    fn user(cursor: u64, text: &str) -> Event {
        Event {
            cursor,
            body: EventBody::UserMessage {
                client_request_id: format!("request-{cursor}"),
                text: text.into(),
                attachments: vec![],
                regenerates: None,
            },
        }
    }

    fn thread(events: Vec<Event>) -> Thread {
        Thread {
            id: "thread".into(),
            title: "History".into(),
            active: true,
            pending: None,
            permission_mode: PermissionMode::default(),
            events,
        }
    }

    #[test]
    fn prepending_an_older_snapshot_keeps_the_live_cursor_and_metadata() {
        let locale = Locale::supported("en").unwrap();
        let tail = thread(vec![
            user(4, "Recent question"),
            Event {
                cursor: 5,
                body: EventBody::ReplyDelta {
                    text: "Live".into(),
                    document_edit: None,
                },
            },
        ]);
        let mut history = PagedHistory {
            thread: tail,
            before: 4,
            context: BTreeMap::new(),
        };
        let mut live = Transcript::from_history_with_context(&history.thread, &[], locale);
        let delta = Event {
            cursor: 6,
            body: EventBody::ReplyDelta {
                text: " reply".into(),
                document_edit: None,
            },
        };
        let question = Event {
            cursor: 7,
            body: EventBody::Question {
                prompt_id: "answer".into(),
                text: "More?".into(),
            },
        };
        for event in [delta, question] {
            history.push(event.clone());
            live.apply(event);
        }
        history.update_state(&live);

        let mut prefix = thread(vec![
            user(1, "Old question"),
            Event {
                cursor: 2,
                body: EventBody::ReplyDelta {
                    text: "Old reply".into(),
                    document_edit: None,
                },
            },
            Event {
                cursor: 3,
                body: EventBody::TurnFinished {
                    outcome: "completed".into(),
                },
            },
        ]);
        prefix.active = false;
        history.prepend(ThreadPage {
            thread: prefix,
            older: None,
            worker_context: vec![],
            unopened_documents: vec![],
            confirmed_post: None,
        });
        let restored = Transcript::from_history_with_context(&history.thread, &[], locale);
        assert_eq!(restored.cursor, 7);
        assert!(restored.active);
        let Pending { id, .. } = restored.pending.unwrap();
        assert_eq!(id, "answer");
        assert_eq!(restored.lines[1].text, "Old reply");
        assert_eq!(restored.lines[3].text, "Live reply");
    }
}
