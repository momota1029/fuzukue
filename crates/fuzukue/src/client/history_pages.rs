use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use fuzukue_server_protocol::{
    negotiation, EditorTab, Event, EventBody, Request, Response, Thread, ThreadPage,
};
use gpui_kit::{px, Context, FollowMode, Window};

use super::{wire, Client, RightArea, Transcript};

// Retain only an event and its inset, not the loaded conversation. A fresh
// opening of the same chat starts at the tail again.
#[derive(Clone, Copy)]
pub(super) struct ChatPosition {
    generation: i64,
    cursor: u64,
    inset: gpui_kit::Pixels,
}

impl ChatPosition {
    fn offset(self, generation: i64, transcript: &Transcript) -> Option<gpui_kit::ListOffset> {
        if self.generation != generation {
            return None;
        }
        let item_ix = transcript.lines.iter().position(|line| line.cursor == self.cursor)?;
        Some(gpui_kit::ListOffset { item_ix, offset_in_item: self.inset })
    }
}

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
    validate_page(response, id, before)
}

pub(super) fn validate_page(response: Response, id: &str, before: Option<u64>) -> Result<ThreadPage> {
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
    pub(super) fn remember_chat_position(&mut self) {
        let (Some(id), Some(opening), Some(transcript)) =
            (&self.selected, &self.selected_opening, &self.transcript) else { return };
        let Some(draft) = self.drafts.get_mut(id) else { return };
        if self.scroll.is_following_tail() {
            // An unfinished restore can be interrupted by another tab switch.
            if self.history_page_task.is_none() {
                draft.reading = None;
            }
            return;
        }
        let top = self.scroll.logical_scroll_top();
        draft.reading = transcript.lines.get(top.item_ix).map(|line| ChatPosition {
            generation: opening.generation,
            cursor: line.cursor,
            inset: top.offset_in_item,
        });
    }

    pub(super) fn restore_chat_position(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(opening), Some(transcript)) =
            (&self.selected, &self.selected_opening, &self.transcript) else { return };
        let Some(draft) = self.drafts.get_mut(id) else { return };
        let Some(position) = draft.reading.take() else { return };
        if !self.scroll.is_following_tail() || self.research.jump.is_some() {
            return; // The reader has already moved.
        }
        if let Some(offset) = position.offset(opening.generation, transcript) {
            self.scroll.scroll_to(offset);
        } else if position.generation == opening.generation
            && self.paged_history.as_ref().is_some_and(|page| position.cursor < page.before)
        {
            draft.reading = Some(position);
            self.load_older_history(false, cx);
        }
    }

    pub(super) fn reset_history_pages(&mut self) {
        self.paged_history = None;
        self.history_page_task = None;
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
            if self.research.jump.is_some() {
                self.load_older_history(true, cx);
            } else if self.right_area_needs_history() {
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
        self.restore_chat_position(cx);
    }

    pub(super) fn load_history_for_right_area(&mut self, cx: &mut Context<Self>) {
        if self.right_area_needs_history() {
            self.load_older_history(true, cx);
        }
    }

    fn right_area_needs_history(&self) -> bool {
        matches!(
            self.right_area,
            Some(RightArea::Inbox | RightArea::Progress)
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
        let entire_prefix = entire_prefix || self.right_area_needs_history();
        self.history_page_task = Some(cx.spawn(async move |view, cx| {
            let result = async {
                if entire_prefix {
                    let mut stream = wire::Connection::connect(address).await?;
                    read_prefix(&mut stream, &id, before).await
                } else {
                    let response = wire::command(address, &Request::GetThreadPage {
                        thread_id: id.clone(), before: Some(before), pending_request: None,
                    }).await?;
                    validate_page(response, &id, Some(before))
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
                        this.prepend_history(page);
                        this.restore_chat_position(cx);
                        if !entire_prefix {
                            this.load_history_for_right_area(cx);
                        }
                    }
                    Err(error) => eprintln!("Failed to load conversation history: {error:#}"),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn prepend_history(&mut self, page: ThreadPage) {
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
        self.locate_research_post();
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
    fn reading_position_follows_an_event_across_pages_but_not_a_reopened_tab() {
        let locale = Locale::supported("en").unwrap();
        let position = ChatPosition { generation: 12, cursor: 4, inset: px(13.) };
        let tail = thread(vec![user(7, "Latest")]);
        let suffix = Transcript::from_history_with_context(&tail, &[], locale);
        assert!(position.offset(12, &suffix).is_none());
        let full = thread(vec![user(1, "Earlier"), user(4, "Reading"), user(7, "Latest")]);
        let transcript = Transcript::from_history_with_context(&full, &[], locale);
        let offset = position.offset(12, &transcript).unwrap();
        assert_eq!(offset.item_ix, 1);
        assert_eq!(offset.offset_in_item, px(13.));
        assert!(position.offset(13, &transcript).is_none());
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
