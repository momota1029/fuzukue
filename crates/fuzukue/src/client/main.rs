#[path = "../chat_ui.rs"]
mod chat_ui;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
mod shot;
#[path = "../math/render.rs"]
#[allow(dead_code)] // The desktop editor uses the other math selection modes.
mod math_render;
#[cfg(test)]
#[path = "../i18n.rs"]
#[allow(dead_code)]
mod i18n;
#[cfg(test)]
#[path = "../test_app.rs"]
#[allow(dead_code)]
mod test_app;
mod attachments;
mod document_browser;
mod document_commands;
mod document_content;
mod document_paths;
mod rich_document;
mod tabs;
mod transcript;
mod wire;

use std::{collections::HashMap, ffi::OsString, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{bail, Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{EditorTab, EventBody, Pending, PermissionMode, PromptKind, Request, Response, ThreadSummary};
use gpui_kit::{
    base::{input::Enter, Disableable as _, Selectable as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        text::TextView,
        v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    px, relative, rems, size, Anchor, AnyElement, Bounds, Context, Entity, FocusHandle, Focusable as _, ScrollHandle, Task, Window,
    WindowBounds, WindowOptions,
};

use crate::{
    chat_ui::{composer_textarea, composing, style_user_bubble},
    document_paths::DocumentPaths,
    tabs::{CloseRequest, Tab, SIDEBAR_WIDTH},
    transcript::{Role, Transcript},
};

struct Draft {
    input: Entity<TextareaState>,
    post: Option<Post>,
    error: Option<String>,
    action_pending: bool,
    worker_answer: Option<String>,
    attachments: attachments::Attachments,
}

struct Post {
    id: String,
    text: String,
    attachment_ids: Vec<String>,
    sending: bool,
}

struct Client {
    address: SocketAddr,
    locale: Locale,
    threads: Vec<ThreadSummary>,
    selected: Option<String>,
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    selected_opening: Option<EditorTab>,
    tab_busy: bool,
    pending_created_tabs: Vec<(EditorTab, String, u64)>,
    closing_tab: Option<EditorTab>,
    document_paths: Result<DocumentPaths, String>,
    tab_focus: FocusHandle,
    close_request: Option<CloseRequest>,
    document_error: Option<String>,
    document_commands: HashMap<String, document_commands::DocumentCommand>,
    edit_reviews: HashMap<fuzukue_server_protocol::DocumentEditReference, document_commands::EditReview>,
    transcript: Option<Transcript>,
    drafts: HashMap<String, Draft>,
    title: Entity<InputState>,
    scroll: ScrollHandle,
    watch: Option<Task<()>>,
    work_watch: Option<Task<()>>,
    open_work: serde_json::Value,
    fetching: bool,
    list_error: Option<String>,
    stream_error: Option<String>,
    results: HashMap<(String, String), String>,
    attachment_images: HashMap<String, Option<std::sync::Arc<gpui_kit::Image>>>,
    opened_attachments: Vec<tempfile::TempDir>,
}

impl Client {
    fn new(
        address: SocketAddr,
        document: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::install_tab_handlers(window, cx);
        let locale = sys_locale::get_locales()
            .find_map(|tag| Locale::supported(&tag))
            .unwrap_or_else(|| Locale::supported("en").expect("English locale"));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("fuzukue-client-thread-title")));
        cx.subscribe_in(&title, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.create_thread(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();

        let mut client = Self {
            address,
            locale,
            title,
            threads: Vec::new(),
            selected: None,
            tabs: Vec::new(),
            active_tab: None,
            selected_opening: None,
            tab_busy: false,
            pending_created_tabs: Vec::new(),
            closing_tab: None,
            document_paths: DocumentPaths::load().map_err(|err| format!("{err:#}")),
            tab_focus: cx.focus_handle(),
            close_request: None,
            document_error: None,
            document_commands: HashMap::new(),
            edit_reviews: HashMap::new(),
            transcript: None,
            drafts: HashMap::new(),
            scroll: ScrollHandle::new(),
            watch: None,
            work_watch: None,
            open_work: serde_json::Value::Null,
            fetching: false,
            list_error: None,
            stream_error: None,
            results: HashMap::new(),
            attachment_images: HashMap::new(),
            opened_attachments: Vec::new(),
        };
        client.load_tabs(document, window, cx);
        client
    }

    fn create_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() || composing(&self.title, window, cx) {
            return;
        }
        let title = self.title.read(cx).value().trim().to_owned();
        if !title.is_empty() {
            self.load_threads(Some(title), window, cx);
        }
    }

    fn load_threads(&mut self, title: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        let creating = title.is_some();
        if creating {
            self.tab_busy = true;
        }
        self.fetching = true;
        self.list_error = None;
        cx.notify();
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let mut created = None;
            let result = async {
                if let Some(title) = &title {
                    let request = Request::CreateThread {
                        title: title.clone(),
                    };
                    match wire::command(address, &request).await? {
                        Response::Thread { thread } => created = Some(thread),
                        response => return Err(unexpected(response)),
                    }
                }
                match wire::command(address, &Request::ListThreads).await? {
                    Response::Threads { threads } => Ok(threads),
                    response => Err(unexpected(response)),
                }
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.fetching = false;
                if creating {
                    this.tab_busy = false;
                }
                if let Some(thread) = &created {
                    if title.as_deref() == Some(this.title.read(cx).value().trim()) {
                        this.title
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    this.threads.push(ThreadSummary {
                        id: thread.id.clone(),
                        title: thread.title.clone(),
                        active: thread.active,
                    });
                }
                match result {
                    Ok(threads) => this.threads = threads,
                    Err(err) => this.list_error = Some(err.to_string()),
                }
                if let Some(thread) = created {
                    this.open_conversation(thread.id, window, cx);
                }
                this.open_queued_documents(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_conversation(&mut self) {
        self.watch = None;
        self.work_watch = None;
        self.open_work = serde_json::Value::Null;
        self.selected = None;
        self.selected_opening = None;
        self.transcript = None;
        self.stream_error = None;
    }

    fn select(&mut self, id: String, opening: EditorTab, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.drafts.entry(id.clone()).or_insert_with(|| {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 7)
                    .placeholder("Write a message")
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            Draft {
                input,
                post: None,
                error: None,
                action_pending: false,
                worker_answer: None,
                attachments: attachments::Attachments::default(),
            }
        });
        draft.input.read(cx).focus_handle(cx).focus(window, cx);
        if self.selected_opening.as_ref() == Some(&opening) {
            return;
        }
        self.selected_opening = Some(opening.clone());
        self.selected = Some(id.clone());
        self.transcript = None;
        self.stream_error = None;
        self.scroll = ScrollHandle::new();
        let address = self.address;
        self.open_work = serde_json::Value::Null;
        let work_id = id.clone();
        let work_tab = opening.clone();
        self.work_watch = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                let result: Result<()> = async {
                    let mut stream = wire::Connection::open(address, &Request::WatchEditorTabOpenWork { tab: work_tab.clone(), thread_id: work_id.clone() }).await?;
                    loop {
                        match stream.receive().await? {
                            Response::OpenWork { thread_id, work } if thread_id == work_id => {
                                view.update_in(cx, |this, _, cx| {
                                    this.open_work = work;
                                    cx.notify();
                                })?;
                            }
                            response => return Err(unexpected(response)),
                        }
                    }
                }.await;
                if result.is_err() {
                    smol::Timer::after(Duration::from_secs(2)).await;
                }
            }
        }));
        // Dropping the old task closes its dedicated connection and discards its queued updates.
        self.watch = Some(cx.spawn_in(window, async move |view, cx| {
            let mut cursor = None;
            let mut document_events = true;
            loop {
                let result: Result<()> = async {
                    if cursor.is_none() {
                        let legacy = Request::GetThread { thread_id: id.clone() };
                        let response = if document_events {
                            match wire::command(address, &Request::GetThreadWithDocumentEvents {
                                thread_id: id.clone(),
                            }).await? {
                                Response::Error { code, .. } if code == "invalid_request" => {
                                    document_events = false;
                                    wire::command(address, &legacy).await?
                                }
                                response => response,
                            }
                        } else {
                            wire::command(address, &legacy).await?
                        };
                        let history = match response {
                            Response::Thread { thread } if thread.id == id => thread,
                            response => return Err(unexpected(response)),
                        };
                        let received_at = history.events.last().map_or(0, |event| event.cursor);
                        view.update_in(cx, |this, window, cx| {
                            for event in &history.events {
                                if let EventBody::UserMessage {
                                    client_request_id, ..
                                } = &event.body
                                {
                                    this.confirm_post(&id, client_request_id, window, cx);
                                }
                                this.queue_created_document(&opening, &id, event);
                            }
                            if !this.threads.iter().any(|thread| thread.id == history.id) {
                                this.threads.push(ThreadSummary {
                                    id: history.id.clone(), title: history.title.clone(), active: history.active,
                                });
                            }
                            this.transcript = Some(Transcript::from_history(history));
                            this.open_queued_documents(window, cx);
                            this.load_transcript_images(cx);
                            this.stream_error = None;
                            this.scroll.scroll_to_bottom();
                            cx.notify();
                        })?;
                        cursor = Some(received_at);
                    }
                    let after = cursor.unwrap_or(0);
                    let request = if document_events {
                        Request::SubscribeEditorTabWithDocumentEvents {
                            tab: opening.clone(), thread_id: id.clone(), after,
                        }
                    } else {
                        Request::SubscribeEditorTab {
                            tab: opening.clone(), thread_id: id.clone(), after,
                        }
                    };
                    let mut stream = wire::Connection::open(address, &request).await?;
                    view.update_in(cx, |this, _, cx| {
                        this.stream_error = None;
                        cx.notify();
                    })?;
                    loop {
                        match stream.receive().await? {
                            Response::Event { thread_id, event } if thread_id == id => {
                                if cursor.is_some_and(|last| event.cursor <= last) {
                                    continue;
                                }
                                if Some(event.cursor - 1) != cursor {
                                    cursor = None;
                                    bail!("Gap in fuzukue-server event history");
                                }
                                let applied_cursor = event.cursor;
                                view.update_in(cx, |this, window, cx| {
                                    if let EventBody::UserMessage {
                                        client_request_id, ..
                                    } = &event.body
                                    {
                                        this.confirm_post(&id, client_request_id, window, cx);
                                    }
                                    this.queue_created_document(&opening, &id, &event);
                                    if let Some(transcript) = &mut this.transcript {
                                        transcript.apply(event);
                                    }
                                    this.open_queued_documents(window, cx);
                                    this.load_transcript_images(cx);
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                })?;
                                cursor = Some(applied_cursor);
                            }
                            Response::Error { code, message } if code == "tab_closed" => {
                                view.update_in(cx, |this, window, cx| this.refresh_tabs(window, cx))?;
                                bail!("{message}");
                            }
                            Response::Error { code, message } if code == "invalid_cursor" => {
                                cursor = None;
                                bail!("{message}");
                            }
                            response => return Err(unexpected(response)),
                        }
                    }
                }
                .await;
                if let Err(err) = result {
                    if view
                        .update_in(cx, |this, _, cx| {
                            this.stream_error = Some(err.to_string());
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                smol::Timer::after(Duration::from_millis(600)).await;
            }
        }));
        cx.notify();
    }

    fn worker_answer(&self, draft: &Draft) -> Option<&Pending> {
        let transcript = self.transcript.as_ref()?;
        let target = draft.worker_answer.as_ref()?;
        transcript.worker_prompts.values().find(|pending| &pending.id == target)
    }

    fn pending_answer(&self, draft: &Draft) -> Option<&Pending> {
        let transcript = self.transcript.as_ref()?;
        transcript.pending.as_ref().or_else(|| self.worker_answer(draft))
            .filter(|pending| pending.kind == PromptKind::Question)
    }

    fn can_send(&self, draft: &Draft) -> bool {
        self.stream_error.is_none()
            && self.transcript.as_ref().is_some_and(|transcript| {
                !transcript.active || self.pending_answer(draft).is_some()
            })
            && !draft.action_pending
            && draft.post.as_ref().is_none_or(|post| !post.sending)
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let draft = &self.drafts[&id];
        if !self.can_send(draft) || composing(&draft.input, window, cx) {
            return;
        }
        if self.pending_answer(draft).is_some() {
            self.answer(window, cx);
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        let Some(attachment_ids) = draft.attachments.pending.iter()
            .map(|file| file.stored.as_ref().map(|stored| stored.id.clone()))
            .collect::<Option<Vec<_>>>() else { return };
        if text.trim().is_empty() && attachment_ids.is_empty() {
            return;
        }
        let draft = self.drafts.get_mut(&id).expect("selected draft");
        let request_id = draft
            .post
            .as_ref()
            .filter(|post| post.text == text && post.attachment_ids == attachment_ids)
            .map_or_else(
                || format!("{:032x}", rand::random::<u128>()),
                |post| post.id.clone(),
            );
        draft.post = Some(Post {
            id: request_id.clone(),
            text: text.clone(),
            attachment_ids: attachment_ids.clone(),
            sending: true,
        });
        draft.error = None;
        let address = self.address;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = wire::command(
                address,
                &Request::PostMessage {
                    thread_id: id.clone(),
                    client_request_id: request_id.clone(),
                    text,
                    attachment_ids,
                },
            )
            .await;
            let _ = view.update(cx, |this, cx| {
                let draft = this.drafts.get_mut(&id).expect("posted draft");
                let Some(post) = draft.post.as_mut().filter(|post| post.id == request_id) else {
                    return;
                };
                match result {
                    Ok(Response::Accepted { thread_id, .. }) if thread_id == id => {
                        // Keep the draft until the server's UserMessage arrives or is replayed.
                        return;
                    }
                    Ok(response @ Response::Error { .. }) => {
                        draft.post = None;
                        draft.error = Some(unexpected(response).to_string());
                    }
                    other => {
                        post.sending = false;
                        draft.error = Some(match other {
                            Ok(response) => unexpected(response).to_string(),
                            Err(err) => err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(pending) = self.pending_answer(&self.drafts[&id]) else {
            return;
        };
        let text = self.drafts[&id].input.read(cx).value().to_string();
        if text.trim().is_empty() || composing(&self.drafts[&id].input, window, cx) {
            return;
        }
        let request = Request::Answer {
            thread_id: id.clone(),
            prompt_id: pending.id.clone(),
            text: text.clone(),
        };
        self.action(id, request, Some(text), window, cx);
    }

    fn decide(&mut self, approved: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(pending) = self.transcript.as_ref().and_then(|t| t.pending.as_ref()) else {
            return;
        };
        if pending.kind != PromptKind::Approval {
            return;
        }
        self.approve_prompt(id, pending.id.clone(), approved, window, cx);
    }

    fn approve_prompt(
        &mut self, thread_id: String, prompt_id: String, approved: bool,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.action(thread_id.clone(), Request::Approve {
            thread_id, prompt_id, approved,
        }, None, window, cx);
    }

    fn worker_controls(&self, index: usize, cx: &Context<Self>) -> Vec<Button> {
        let Some(thread) = self.selected.as_ref() else { return Vec::new() };
        let Some(prompt) = self.transcript.as_ref()
            .and_then(|transcript| transcript.worker_prompts.get(&index))
        else { return Vec::new() };
        let disabled = self.stream_error.is_some() || self.drafts[thread].action_pending;
        match prompt.kind {
            PromptKind::Question => {
                let prompt_id = prompt.id.clone();
                vec![Button::new(format!("worker-answer-{index}"))
                    .label("Answer")
                    .ghost()
                    .xsmall()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(thread) = this.selected.as_ref() else { return };
                        let draft = this.drafts.get_mut(thread).expect("selected draft");
                        draft.worker_answer = Some(prompt_id.clone());
                        draft.input.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))]
            }
            PromptKind::Approval => [("Approve", true), ("Decline", false)].into_iter().map(|(label, approved)| {
                let thread = thread.clone();
                let prompt_id = prompt.id.clone();
                Button::new(format!("worker-{label}-{index}"))
                    .label(label)
                    .ghost()
                    .xsmall()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.approve_prompt(thread.clone(), prompt_id.clone(), approved, window, cx)
                    }))
            }).collect(),
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if !self.transcript.as_ref().is_some_and(|t| t.active) {
            return;
        }
        self.action(
            id.clone(),
            Request::Cancel { thread_id: id },
            None,
            window,
            cx,
        );
    }

    fn action(
        &mut self,
        id: String,
        request: Request,
        answer: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(&id).expect("selected draft");
        if draft.action_pending || self.stream_error.is_some() {
            return;
        }
        draft.action_pending = true;
        draft.error = None;
        let address = self.address;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = wire::command(address, &request).await;
            let _ = view.update_in(cx, |this, window, cx| {
                let draft = this.drafts.get_mut(&id).expect("action draft");
                draft.action_pending = false;
                match result {
                    Ok(Response::Accepted { thread_id, .. }) if thread_id == id => {
                        if let Some(text) = answer {
                            if draft.input.read(cx).value().as_ref() == text
                                && !composing(&draft.input, window, cx)
                            {
                                draft
                                    .input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }
                    }
                    Ok(response) => draft.error = Some(unexpected(response).to_string()),
                    Err(err) => draft.error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_post(
        &mut self,
        id: &str,
        request_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(id).expect("watched draft");
        if draft
            .post
            .as_ref()
            .is_some_and(|post| post.id == request_id)
        {
            let post = draft.post.take().expect("matching post");
            draft.attachments.pending.retain(|file| {
                file.stored.as_ref().is_none_or(|stored| !post.attachment_ids.contains(&stored.id))
            });
            if draft.input.read(cx).value().as_ref() == post.text
                && !composing(&draft.input, window, cx)
            {
                draft
                    .input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            draft.error = None;
        }
    }

    fn get_result(
        &mut self,
        thread_id: String,
        result_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (thread_id.clone(), result_id.clone());
        self.results.insert(key.clone(), "Loading result…".into());
        cx.notify();
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let response = wire::command(
                address,
                &Request::GetResult {
                    thread_id,
                    result_id,
                },
            )
            .await;
            let text = match response {
                Ok(Response::Result { result }) => {
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string())
                }
                Ok(Response::Error { code, message }) => format!("{code}: {message}"),
                Ok(response) => unexpected(response).to_string(),
                Err(error) => error.to_string(),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.results.insert(key, text);
                cx.notify();
            });
        })
        .detach();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tabs_available = !self.tab_busy && !self.fetching && self.close_request.is_none();
        let can_create = tabs_available && !self.title.read(cx).value().trim().is_empty();
        let border = theme.border;
        let muted = theme.muted_foreground;
        let sidebar = theme.sidebar;
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .bg(sidebar)
            .border_r_1()
            .border_color(border)
            .child(self.tab_list(cx))
            .child(
                h_flex()
                    .h(px(44.))
                    .flex_shrink_0()
                    .px_4()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(self.locale.text("fuzukue-client-threads")),
                    )
                    .child(
                        Button::new("refresh-threads")
                            .label(self.locale.text("fuzukue-client-refresh"))
                            .ghost()
                            .xsmall()
                            .disabled(self.fetching)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.load_threads(None, window, cx)
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("threads")
                    .px_2()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_1()
                    .children(self.threads.iter().map(|thread| {
                        let id = thread.id.clone();
                        Button::new(format!("thread-{id}"))
                            .accessibility_label(thread.title.clone())
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_left()
                                    .child(thread.title.clone()),
                            )
                            .selected(self.selected.as_ref() == Some(&id))
                            .disabled(!tabs_available)
                            .ghost()
                            .w_full()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_conversation(id.clone(), window, cx);
                            }))
                    })),
            )
            .children(self.list_error.as_ref().map(|error| {
                div()
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child(error.clone())
            }))
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        Input::new(&self.title)
                            .small()
                            .disabled(self.fetching || !tabs_available)
                            .aria_label(self.locale.text("fuzukue-client-thread-title")),
                    )
                    .child(
                        Button::new("new-thread")
                            .label(self.locale.text("fuzukue-client-new-thread"))
                            .small()
                            .disabled(!can_create)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_thread(window, cx)),
                            ),
                    ),
            )
    }

    fn permission_menu(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let transcript = self.transcript.as_ref()?;
        let current = transcript.permission_mode;
        let disabled = transcript.active || self.drafts[id].action_pending || self.stream_error.is_some();
        let locale = self.locale.clone();
        let id = id.to_owned();
        let view = cx.weak_entity();
        Some(Button::new("permission-mode")
            .label(permission_label(&locale, current))
            .ghost()
            .small()
            .disabled(disabled)
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                for mode in PermissionMode::LEVELS {
                    let view = view.clone();
                    let id = id.clone();
                    menu = menu.item(PopupMenuItem::new(permission_label(&locale, mode))
                        .checked(mode == current)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.action(id.clone(), Request::SetPermissionMode {
                                    thread_id: id.clone(), mode,
                                }, None, window, cx);
                            });
                        }));
                }
                menu
            }).into_any_element())
    }

    fn conversation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let title = self
            .threads
            .iter()
            .find(|thread| self.selected.as_ref() == Some(&thread.id))
            .map(|thread| thread.title.as_str())
            .unwrap_or("fuzukue-client");
        let background = theme.background;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let bubble = theme.secondary;
        let status = if self.stream_error.is_some() {
            Some("Reconnecting")
        } else {
            match &self.transcript {
                Some(transcript) if transcript.pending.is_some() => {
                    Some(self.locale.text("fuzukue-client-waiting-for-response"))
                }
                Some(transcript) if transcript.active => {
                    Some(transcript.progress.as_deref().unwrap_or("Replying"))
                }
                None if self.selected.is_some() => Some("Loading history"),
                _ => None,
            }
        };

        let transcript = v_flex()
            .id("history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(700.))
                    .mx_auto()
                    .px_6()
                    .py_5()
                    .gap_5()
                    .children(
                        self.transcript
                            .iter()
                            .flat_map(|t| t.lines.iter())
                            .enumerate()
                            .map(|(index, line)| {
                                let text = line.text.clone();
                                match line.role {
                                    Role::User => div().flex().justify_end().child(
                                        style_user_bubble(
                                            v_flex().gap_2().max_w(relative(0.82)).px_4().py_3().bg(bubble),
                                            rems(0.75),
                                        )
                                        .when(!text.is_empty(), |bubble| bubble.child(text))
                                        .when(!line.attachments.is_empty(), |bubble| {
                                            bubble.child(self.message_files(&line.attachments, cx))
                                        }),
                                    ),
                                    Role::Reply => div()
                                        .child(TextView::markdown(format!("reply-{index}"), text))
                                        .children(self.transcript.as_ref()
                                            .and_then(|transcript| transcript.document_edits.get(&index))
                                            .map(|reference| self.proposal_controls(index, reference, cx))),
                                    Role::Status => {
                                        if let Some(creation) = self.transcript.as_ref()
                                            .and_then(|transcript| transcript.document_candidates.get(&index))
                                        {
                                            return div().text_sm().text_color(muted).child(
                                                v_flex().items_start().gap_1()
                                                    .child(self.locale.text("fuzukue-client-created-documents"))
                                                    .children(creation.documents.iter().map(|document| {
                                                        let id = document.id.clone();
                                                        Button::new(format!("created-document-{index}-{id}"))
                                                            .label(document.locator.relative_path.clone())
                                                            .ghost().small()
                                                            .disabled(self.tab_busy)
                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                this.open_document_id(id.clone(), window, cx);
                                                            }))
                                                    })),
                                            );
                                        }
                                        let mut row = div().text_sm().text_color(muted).child(text)
                                            .children(self.worker_controls(index, cx));
                                        if let (Some(thread_id), Some(result_id)) =
                                            (self.selected.clone(), line.result_id.clone())
                                        {
                                            let key = (thread_id.clone(), result_id.clone());
                                            let content = self.results.get(&key).cloned();
                                            row = row.child(
                                                Button::new(format!("result-{index}"))
                                                    .label("Get result")
                                                    .ghost()
                                                    .xsmall()
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.get_result(
                                                                thread_id.clone(),
                                                                result_id.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            );
                                            if let Some(content) = content {
                                                row = row.child(div().child(content));
                                            }
                                        }
                                        row
                                    }
                                }
                            }),
                    )
                    .when(
                        self.selected.is_none() && !self.fetching && self.list_error.is_none(),
                        |view| {
                            view.child(
                                div()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Create a thread to start chatting."),
                            )
                        },
                    ),
            );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(background)
            .child(
                h_flex()
                    .h(px(60.))
                    .flex_shrink_0()
                    .gap_4()
                    .px_6()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_lg()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(title.to_owned()),
                    )
                    .children(status.map(|text| {
                        div()
                            .max_w(relative(0.6))
                            .truncate()
                            .text_sm()
                            .text_color(muted)
                            .child(text.to_owned())
                    }))
                    .when(self.selected.is_some(), |header| {
                        header.child(Button::new("inbox")
                            .label(self.locale.text("fuzukue-client-inbox")).ghost().small()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_inbox(cx))))
                    }),
            )
            .when(self.open_work["todos"].as_array().is_some_and(|v| !v.is_empty()) || self.open_work["jobs"].as_array().is_some_and(|v| !v.is_empty()), |container| {
                let items = ["todos", "jobs"].into_iter().flat_map(|key| {
                    self.open_work[key].as_array().into_iter().flatten().filter_map(move |item| {
                        let text = item["text"].as_str()?;
                        let state = item["state"].as_str()?;
                        let label = match (key, state) {
                            ("todos", "doing") => self.locale.text("fuzukue-client-doing"),
                            ("todos", _) => self.locale.text("fuzukue-client-todo"),
                            _ => self.locale.text("fuzukue-client-job"),
                        };
                        Some(format!("{label}: {text}"))
                    })
                }).collect::<Vec<_>>();
                container.child(v_flex().px_6().py_2().gap_1().border_b_1().border_color(border).text_sm().text_color(muted)
                    .children(items.into_iter().map(|item| div().truncate().child(item))))
            })
            .children(self.inbox_panel(cx))
            .child(transcript)
            .children(self.selected.as_ref().and_then(|id| {
                let draft = &self.drafts[id];
                let transcript = self.transcript.as_ref()?;
                let enabled = self.stream_error.is_none() && !draft.action_pending;
                let approval = transcript
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.kind == PromptKind::Approval);
                Some(
                    h_flex()
                        .gap_2()
                        .px_6()
                        .pb_2()
                        .when(approval, |row| {
                            row.child(
                                Button::new("approve")
                                    .label("Approve")
                                    .small()
                                    .disabled(!enabled)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.decide(true, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("decline")
                                    .label("Decline")
                                    .small()
                                    .disabled(!enabled)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.decide(false, window, cx)
                                    })),
                            )
                        })
                        .when(transcript.active, |row| {
                            row.child(
                                Button::new("cancel")
                                    .label("Stop reply")
                                    .small()
                                    .disabled(!enabled)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.cancel(window, cx)),
                                    ),
                            )
                        }),
                )
            }))
            .children(self.selected.as_ref().map(|id| {
                let draft = &self.drafts[id];
                let input = draft.input.clone();
                let answering = self.pending_answer(draft).is_some();
                let answering_worker = self.worker_answer(draft).is_some();
                let has_text = !input.read(cx).value().trim().is_empty();
                let files = &draft.attachments.pending;
                let ready = files.iter().all(|file| file.stored.is_some());
                let enabled = self.can_send(draft) && if answering {
                    has_text
                } else {
                    ready && (has_text || !files.is_empty())
                };
                let sending = draft.post.as_ref().is_some_and(|post| post.sending);
                let label = if sending {
                    "Sending"
                } else if answering
                {
                    "Answer"
                } else {
                    "Send"
                };
                v_flex()
                    .w_full()
                    .max_w(px(700.))
                    .mx_auto()
                    .gap_2()
                    .px_6()
                    .pb_5()
                    .when(answering_worker, |composer| {
                        composer.child(h_flex().gap_2().text_sm().text_color(muted)
                            .child("Answering worker")
                            .child(Button::new("leave-worker-answer").label("Back to chat").ghost().xsmall()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(thread) = &this.selected {
                                        this.drafts.get_mut(thread).expect("selected draft").worker_answer = None;
                                        cx.notify();
                                    }
                                }))))
                    })
                    .when(!files.is_empty(), |composer| composer.child(self.pending_files(id, cx)))
                    .children(
                        self.stream_error
                            .as_ref()
                            .or(draft.error.as_ref())
                            .map(|error| div().text_sm().text_color(muted).child(error.clone())),
                    )
                    .child(
                        h_flex()
                            .items_end()
                            .gap_3()
                            .rounded_lg()
                            .border_1()
                            .border_color(border)
                            .p_2()
                            .pl_3()
                            .children(self.permission_menu(id, cx))
                            .child(Button::new("attach")
                                .label(self.locale.text("fuzukue-client-attach")).ghost().small()
                                .disabled(sending || files.len() >= fuzukue_server_protocol::MAX_MESSAGE_ATTACHMENTS)
                                .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx))))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .capture_action(cx.listener(
                                        move |this, action: &Enter, window, cx| {
                                            if composing(&input, window, cx) {
                                                cx.stop_propagation();
                                            } else if action.secondary && !action.shift {
                                                this.send(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(composer_textarea(&draft.input, "Message").on_paste({
                                        let client = cx.weak_entity();
                                        move |item, _, cx| client.update(cx, |this, cx| {
                                            this.paste_files(item, cx)
                                        }).unwrap_or(false)
                                    })),
                            )
                            .child(
                                Button::new("send")
                                    .label(label)
                                    .primary()
                                    .small()
                                    .disabled(!enabled)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.send(window, cx)),
                                    ),
                            ),
                    )
            }))
    }
}

impl Render for Client {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let foreground = cx.theme().foreground;
        let content = match self.active_document() {
            Some(Ok(viewer)) => v_flex().size_full()
                .child(div().flex_1().min_h_0().w_full().child(viewer.clone()))
                .children(self.document_command(&viewer, cx))
                .into_any_element(),
            Some(Err(message)) => div().p_4().child(message).into_any_element(),
            None => self.conversation(cx).into_any_element(),
        };
        h_flex()
            .track_focus(&self.tab_focus)
            .size_full()
            .text_color(foreground)
            .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
                if let Some(thread) = this.selected.clone() {
                    this.queue_paths(thread, paths.paths().to_vec(), cx);
                }
            }))
            .child(self.sidebar(cx))
            .child(
                v_flex()
                    .flex_1()
                    .size_full()
                    .min_w_0()
                    .children(self.tab_notice(cx))
                    .child(div().flex_1().min_h_0().w_full().child(content)),
            )
    }
}

fn permission_label(locale: &Locale, mode: PermissionMode) -> &'static str {
    locale.text(match mode {
        PermissionMode::Confirm => "chat-ask-every-time",
        PermissionMode::AcceptEdits => "chat-approve-edits-automatically",
        PermissionMode::Plan => "chat-plan-only",
        PermissionMode::Auto => "chat-permission-auto",
        PermissionMode::AllowAll => "chat-permission-allow-all",
    })
}

fn unexpected(response: Response) -> anyhow::Error {
    match response {
        Response::Error { message, .. } => anyhow::anyhow!("{message}"),
        _ => anyhow::anyhow!("Unexpected response from fuzukue-server"),
    }
}

fn launch_args(args: impl IntoIterator<Item = OsString>) -> Result<(SocketAddr, Option<PathBuf>)> {
    let mut args = args.into_iter();
    let mut document = None;
    let mut address = None;
    while let Some(arg) = args.next() {
        if arg == "--document" && document.is_none() {
            document = Some(args.next().context("Expected a local document path")?.into());
        } else if address.is_none() && !arg.to_string_lossy().starts_with('-') {
            address = Some(arg.to_string_lossy().parse::<SocketAddr>()
                .context("Expected a TCP address such as 127.0.0.1:7878")?);
        } else {
            bail!("Usage: fuzukue-client [ADDRESS] [--document PATH]");
        }
    }
    Ok((address.unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 7878))), document))
}

fn main() -> Result<()> {
    let args = std::env::args_os().skip(1);
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    let mut args = args.peekable();
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    if args.next_if(|arg| arg == "--headless-document").is_some() {
        let path = args.next().context("Expected a local document path")?;
        let output = args.next().context("Expected capture output directory")?;
        return rich_document::shot::run(path.into(), output.into());
    }
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    let capture = if args.next_if(|arg| arg == "--headless-shot").is_some() {
        Some((
            args.next()
                .context("Expected capture output directory")?
                .into(),
            args.next().context("Expected fixture address")?,
        ))
    } else {
        None
    };
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    if let Some((output, address)) = capture {
        let attachments = args.next_if(|arg| arg == "--attachments").is_some();
        let editor = args.next_if(|arg| arg == "--document-workspace").is_some();
        let (address, document) = launch_args(std::iter::once(address).chain(args))?;
        return shot::run(output, address, attachments, editor, document);
    }

    let (address, document) = launch_args(args)?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_quit_mode(gpui_kit::QuitMode::LastWindowClosed);
            gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("fuzukue-client");
                cx.new(|cx| Client::new(address, document, window, cx))
            })
            .expect("open fuzukue-client window");
        });
    Ok(())
}

fn window_options(cx: &gpui_kit::App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(980.), px(690.)),
            cx,
        ))),
        ..Default::default()
    }
}
