use std::net::SocketAddr;

use anyhow::Result;
use fuzukue_server_protocol::{
    DocumentParentExpectation, EditorTab, EditorTabTarget, Request, Response,
};
use gpui_kit::{component::input::TextareaState, prelude::*, Context, Entity, Window};

use super::{composing, unexpected, wire, Client};

pub(super) struct AppChat {
    pub(super) input: Entity<TextareaState>,
    pub(super) sending: bool,
    pub(super) error: Option<String>,
    pub(super) thread: Option<String>,
    pub(super) hovered: bool,
    pub(super) pinned: bool,
    retry: Option<AppPost>,
}

// The workspace selects a local draft. All workspaces on one document
// share its parent conversation, never the document-edit command or context.
#[derive(Clone)]
pub(super) struct AppPost {
    key: (String, u64),
    pub(super) opening: EditorTab,
    thread: Option<String>,
    id: String,
    text: String,
}

impl AppPost {
    pub(super) async fn target(&self, address: SocketAddr) -> Result<EditorTabTarget> {
        let thread_id = if let Some(thread) = &self.thread {
            thread.clone()
        } else {
            // This request and the subsequent post each have their own
            // receipt. Retry both with stable IDs after a lost response.
            let request = Request::NewDocumentConversation {
                document_id: self.key.0.clone(),
                client_request_id: format!("parent-{}", self.id),
                expected_parent: DocumentParentExpectation::Unassigned,
            };
            match wire::command(address, &request).await? {
                Response::DocumentParentChanged {
                    document_id,
                    thread_id,
                } if document_id == self.key.0 => thread_id,
                other => return Err(unexpected(other)),
            }
        };
        Ok(EditorTabTarget::Conversation { thread_id })
    }
}

impl Client {
    pub(super) fn app_chat_state(&self, document_id: &str, cx: &Context<Self>) -> (bool, bool) {
        self.app_chats
            .iter()
            .filter(|((id, _), _)| id == document_id)
            .fold((false, false), |(draft, sending), (_, chat)| {
                (
                    draft || !chat.input.read(cx).value().is_empty(),
                    sending || chat.sending,
                )
            })
    }

    pub(super) fn ensure_app_chat(
        &mut self,
        document_id: &str,
        number: u64,
        viewer: &Entity<super::rich_document::Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let thread = self
            .tabs
            .iter()
            .filter_map(|t| t.document.as_ref())
            .find(|doc| doc.id == document_id)
            .and_then(|doc| doc.parent.as_ref())
            .map(|p| p.thread_id.clone());
        self.app_chats
            .entry((document_id.into(), number))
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
            })
            .thread = thread;
    }

    pub(super) fn send_app_chat(
        &mut self,
        owner: &(String, u64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_busy || self.close_request.is_some() || self.local_tab_active() {
            return;
        }
        let Some(tab) = self.active_tab.and_then(|i| self.tabs.get(i)) else {
            return;
        };
        let Some(doc) = &tab.document else { return };
        let Some(number) = tab
            .viewer
            .as_ref()
            .and_then(|v| v.read(cx).app_workspace_number())
        else {
            return;
        };
        let key = (doc.id.clone(), number);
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
        let thread = doc.parent.as_ref().map(|p| p.thread_id.clone());
        let post = match &chat.retry {
            Some(post)
                if post.text == text && post.thread == thread && post.opening == tab.opening =>
            {
                post.clone()
            }
            _ => AppPost {
                key,
                opening: tab.opening.clone(),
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
        // The snapshot fetched for this send must still contain the exact
        // opening and the expected parent. Never redirect to the active tab.
        let parent = self
            .tabs
            .iter()
            .find(|t| t.opening == post.opening)
            .and_then(|t| t.document.as_ref())
            .filter(|d| d.id == post.key.0)
            .and_then(|d| d.parent.as_ref());
        let source = source.filter(|source| {
            self.tabs.iter().any(|t| &t.opening == source)
                && matches!(&source.target, EditorTabTarget::Conversation { thread_id }
                    if parent.is_some_and(|p| p.thread_id == *thread_id))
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
        chat.thread = Some(thread.clone());
        if let Some(retry) = &mut chat.retry {
            retry.thread = Some(thread.clone());
        }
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
                let session = super::ui::Session::for_workspace(post.opening, post.key.1);
                Self::serve_post(view, cx, address, source, post.id, stream, session).await;
            }
        })
        .detach();
    }
}
