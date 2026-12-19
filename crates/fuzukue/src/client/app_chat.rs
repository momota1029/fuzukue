use std::net::SocketAddr;

use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{component::input::TextareaState, prelude::*, Context, Entity, Window};

use super::{composing, unexpected, wire, Client};

// The same source can be reopened, and a bundled app has no server document.
// A viewer's identity plus its monotone workspace number names exactly one VM.
pub(super) type AppKey = (gpui_kit::EntityId, u64);

pub(super) struct AppChat {
    pub(super) input: Entity<TextareaState>,
    pub(super) sending: bool,
    pub(super) error: Option<String>,
    pub(super) thread: Option<String>,
    pub(super) hovered: bool,
    pub(super) pinned: bool,
    retry: Option<AppPost>,
}

// Each live workspace owns its conversation, even when several instances
// use the same program. Sending a message leaves document metadata alone.
#[derive(Clone)]
pub(super) struct AppPost {
    key: AppKey,
    pub(super) opening: Option<EditorTab>,
    thread: Option<String>,
    id: String,
    text: String,
}

impl AppPost {
    pub(super) async fn target(
        &self,
        address: SocketAddr,
        locale: fuzukue_i18n::Locale,
    ) -> Result<EditorTabTarget> {
        let thread_id = if let Some(thread) = &self.thread {
            thread.clone()
        } else {
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("number", self.key.1.to_string());
            let name = locale.format("editor-app-workspace", &args);
            let title = if self.opening.is_none() {
                format!("{} · {name}", locale.text("editor-app-book"))
            } else {
                name
            };
            match wire::command(address, &Request::CreateThread { title }).await? {
                Response::Thread { thread } => thread.id,
                other => return Err(unexpected(other)),
            }
        };
        Ok(EditorTabTarget::Conversation { thread_id })
    }
}

impl Client {
    // Keep the ID even when opening the conversation tab fails. Retry the
    // same post in that thread and never redirect it to the selected workspace.
    pub(super) fn bind_app_thread(&mut self, post: &AppPost, target: &EditorTabTarget) -> bool {
        let EditorTabTarget::Conversation { thread_id } = target else {
            return false;
        };
        let Some(chat) = self.app_chats.get_mut(&post.key) else {
            return false;
        };
        let Some(retry) = chat.retry.as_mut().filter(|r| r.id == post.id) else {
            return false;
        };
        if !chat.sending || chat.thread.as_ref().is_some_and(|id| id != thread_id) {
            return false;
        }
        chat.thread = Some(thread_id.clone());
        retry.thread = chat.thread.clone();
        true
    }

    pub(super) fn app_chat_state(
        &self,
        viewer: Option<&Entity<super::rich_document::Viewer>>,
        cx: &Context<Self>,
    ) -> (bool, bool) {
        let Some(viewer) = viewer else {
            return (false, false);
        };
        self.app_chats
            .iter()
            .filter(|((id, _), _)| *id == viewer.entity_id())
            .fold((false, false), |(draft, sending), (_, chat)| {
                (
                    draft || !chat.input.read(cx).value().is_empty(),
                    sending || chat.sending,
                )
            })
    }

    pub(super) fn ensure_app_chat(
        &mut self,
        number: u64,
        viewer: &Entity<super::rich_document::Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.app_chats
            .entry((viewer.entity_id(), number))
            .or_insert_with(|| {
                let label = self.locale.text("fuzukue-client-app-chat-message");
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 4)
                        .placeholder(label)
                });
                let viewer = viewer.downgrade();
                cx.observe(&input, move |this, input, cx| {
                    let pending = input.read(cx).text().len() > 0;
                    let _ = viewer.update(cx, |v, cx| v.app_chat_changed(number, pending, cx));
                    this.report_tab_drafts();
                    cx.notify();
                })
                .detach();
                AppChat {
                    input,
                    retry: None,
                    sending: false,
                    error: None,
                    thread: None,
                    hovered: false,
                    pinned: false,
                }
            });
    }

    pub(super) fn active_app_host(
        &self,
    ) -> Option<(&Entity<super::rich_document::Viewer>, Option<&EditorTab>)> {
        if self.book_active {
            return Some((self.book.as_ref()?, None));
        }
        if self.local_tab_active() {
            return None;
        }
        let tab = self.tabs.get(self.active_tab?)?;
        Some((tab.viewer.as_ref()?, Some(&tab.opening)))
    }

    pub(super) fn send_app_chat(
        &mut self,
        owner: &AppKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_busy
            || self.close_request.is_some()
            || self.sidebar_search.visible
            || self.right_area == Some(super::RightArea::History)
        {
            return;
        }
        let Some((viewer, opening)) = self.active_app_host() else {
            return;
        };
        let Some(number) = viewer.read(cx).app_workspace_number() else {
            return;
        };
        let key = (viewer.entity_id(), number);
        let opening = opening.cloned();
        if &key != owner {
            return;
        }
        let Some(chat) = self.app_chats.get_mut(&key) else {
            return;
        };
        if chat.sending || composing(&chat.input, window, cx) {
            return;
        }
        let text = chat.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let thread = chat.thread.clone();
        let post = match &chat.retry {
            Some(post) if post.text == text && post.thread == thread && post.opening == opening => {
                post.clone()
            }
            _ => AppPost {
                key,
                opening,
                thread,
                id: format!("{:032x}", rand::random::<u128>()),
                text,
            },
        };
        chat.retry = Some(post.clone());
        chat.sending = true;
        chat.error = None;
        self.report_tab_drafts();
        self.open_app_conversation(post, window, cx);
    }

    pub(super) fn post_app_chat(
        &mut self,
        post: AppPost,
        source: Option<EditorTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = source.filter(|source| {
            self.tabs.iter().any(|t| &t.opening == source)
                && match &post.opening {
                    Some(editor) => self.tabs.iter().any(|t| &t.opening == editor &&
                        t.viewer.as_ref().is_some_and(|v| v.entity_id() == post.key.0)),
                    None => self.book.as_ref().is_some_and(|v| v.entity_id() == post.key.0),
                }
                && matches!(&source.target, EditorTabTarget::Conversation { thread_id }
                    if self.app_chats.get(&post.key).and_then(|c| c.thread.as_ref()) == Some(thread_id))
        });
        let Some(chat) = self.app_chats.get_mut(&post.key) else {
            return;
        };
        if !chat.sending || !chat.retry.as_ref().is_some_and(|r| r.id == post.id) {
            return;
        }
        let Some(source) = source else {
            chat.sending = false;
            chat.pinned = true;
            chat.error = Some(self.document_error.clone().unwrap_or_else(|| {
                self.locale
                    .text("fuzukue-client-document-unavailable")
                    .into()
            }));
            self.report_tab_drafts();
            cx.notify();
            return;
        };
        let EditorTabTarget::Conversation { thread_id } = &source.target else {
            unreachable!()
        };
        let thread = thread_id.clone();
        let address = self.address;
        if !self.threads.iter().any(|t| t.id == thread) {
            self.load_threads(None, window, cx);
        }
        cx.spawn_in(window, async move |view, cx| {
            let request = Request::PostMessage {
                thread_id: thread.clone(),
                client_request_id: post.id.clone(),
                text: post.text.clone(),
                attachment_ids: Vec::new(),
            };
            let result = wire::post(address, Some(&source), request).await;
            let stream = view.update_in(cx, |this, window, cx| {
                let chat = this.app_chats.get_mut(&post.key)?;
                if this.address != address || !chat.retry.as_ref().is_some_and(|r| r.id == post.id)
                {
                    return None;
                }
                chat.sending = false;
                let stream = match result {
                    Ok((Response::Accepted { thread_id, .. }, stream)) if thread_id == thread => {
                        chat.retry = None;
                        if chat.input.read(cx).value().as_ref() == post.text
                            && !composing(&chat.input, window, cx)
                        {
                            chat.input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        stream
                    }
                    Ok((response, _)) => {
                        if matches!(response, Response::Error { .. }) {
                            chat.retry = None;
                        }
                        chat.error = Some(unexpected(response).to_string());
                        None
                    }
                    Err(err) => {
                        chat.error = Some(err.to_string());
                        None
                    }
                };
                chat.pinned |= chat.error.is_some();
                this.report_tab_drafts();
                cx.notify();
                stream
            });
            if let Ok(Some(stream)) = stream {
                // Older peers can carry the conversation but cannot decode a
                // built-in app handle or enforce this workspace contract.
                let session = if stream
                    .supports(fuzukue_server_protocol::negotiation::DESK_YUMARK_APP)
                    == Some(true)
                {
                    super::ui::Session::for_workspace(post.key)
                } else {
                    super::ui::Session::default()
                };
                Self::serve_post(view, cx, address, source, post.id, stream, session).await;
            }
        })
        .detach();
    }
}
