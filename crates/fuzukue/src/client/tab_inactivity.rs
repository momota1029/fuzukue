use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{AppContext as _, Context, Task, Window, component::WindowExt as _};

use super::{Client, unexpected, wire};

#[derive(Default)]
pub(super) struct TabInactivity {
    window: Option<(SocketAddr, String)>,
    task: Option<Task<()>>,
    pub(super) refresh_pending: bool,
}

impl Drop for TabInactivity {
    fn drop(&mut self) {
        // Retire only when the view and its local drafts are being dropped. In
        // particular, a broken watch connection cannot retire a live editor.
        self.task.take();
        if let Some((address, window_id)) = self.window.take() {
            smol::block_on(smol::future::race(
                async {
                    let _ =
                        wire::command(address, &Request::CloseEditorTabDraftSession { window_id })
                            .await;
                },
                async {
                    smol::Timer::after(Duration::from_millis(250)).await;
                },
            ));
        }
    }
}

impl Client {
    fn conversation_has_draft(&self, thread_id: &str, cx: &Context<Self>) -> bool {
        self.drafts.get(thread_id).is_some_and(|draft| {
            !draft.input.read(cx).value().is_empty()
                || draft.post.is_some()
                || draft.action_pending
                || draft.picking_attachments
                || !draft.attachments.pending.is_empty()
        })
    }

    pub(super) fn tab_has_draft(&self, tab: &super::tabs::Tab, cx: &Context<Self>) -> bool {
        match &tab.opening.target {
            EditorTabTarget::Conversation { thread_id } => {
                self.conversation_has_draft(thread_id, cx)
            }
            _ => tab.has_unsaved_changes(cx) || tab.memo.as_ref().is_some_and(|memo| memo.saving),
        }
    }

    pub(super) fn record_active_tab_use(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.active_tab else { return };
        let tab = &mut self.tabs[index];
        if tab
            .last_activity
            .is_some_and(|last| last.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        tab.last_activity = Some(Instant::now());
        let request = Request::RecordEditorTabUse {
            tab: tab.opening.clone(),
        };
        let address = self.address;
        cx.background_spawn(async move {
            let _ = wire::command(address, &request).await;
        })
        .detach();
    }

    pub(super) fn check_drafts(
        &self,
        tabs: Vec<EditorTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<EditorTab> {
        if self.tab_busy || self.close_request.is_some() || window.has_active_dialog(cx) {
            return Vec::new();
        }
        let active = self
            .active_tab
            .map(|index| &self.tabs[index].opening.target);
        // An active editor can accept input at any time. A background editor
        // must record use on the server before it can become active.
        tabs.into_iter()
            .filter(|opening| {
                if active == Some(&opening.target) {
                    return false;
                }
                if let EditorTabTarget::Conversation { thread_id } = &opening.target {
                    return !self.conversation_has_draft(thread_id, cx);
                }
                !self
                    .tabs
                    .iter()
                    .any(|tab| tab.opening.target == opening.target && self.tab_has_draft(tab, cx))
            })
            .collect()
    }

    pub(super) fn refresh_after_inactivity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inactivity.refresh_pending && !self.tab_busy && self.close_request.is_none() {
            self.inactivity.refresh_pending = false;
            self.refresh_tabs(window, cx);
        }
    }

    pub(super) fn start_draft_session(
        &mut self,
        document: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_busy = true;
        let address = self.address;
        let window_id = format!("{:032x}", rand::random::<u128>());
        self.inactivity.window = Some((address, window_id.clone()));
        self.inactivity.task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut startup = Some(document);
            loop {
                let session = async {
                    let mut connection = wire::Connection::open(
                        address,
                        &Request::WatchEditorTabDrafts {
                            window_id: Some(window_id.clone()),
                        },
                    )
                    .await?;
                    match connection.bounded_receive().await? {
                        Response::EditorTabDraftSession => Ok(connection),
                        response => Err(unexpected(response)),
                    }
                }
                .await;

                if let Ok(mut connection) = session {
                    let initial = startup.take();
                    if view
                        .update_in(cx, |this, window, cx| {
                            if let Some(document) = initial {
                                this.tab_busy = false;
                                this.load_tabs(document, window, cx);
                            } else {
                                this.inactivity.refresh_pending = true;
                                this.refresh_after_inactivity(window, cx);
                            }
                        })
                        .is_err()
                    {
                        return;
                    }

                    let _: Result<()> = async {
                        loop {
                            let Response::CheckEditorTabDrafts { tabs } =
                                connection.receive().await?
                            else {
                                anyhow::bail!("Expected an editor draft check");
                            };
                            let clean = view.update_in(cx, |this, window, cx| {
                                this.check_drafts(tabs, window, cx)
                            })?;
                            connection
                                .send(&Request::EditorTabDraftCheck { clean })
                                .await?;
                            let response = connection.receive().await?;
                            let Response::EditorTabDraftCheckFinished { changed } = response else {
                                return Err(unexpected(response));
                            };
                            if changed {
                                view.update_in(cx, |this, window, cx| {
                                    this.inactivity.refresh_pending = true;
                                    this.refresh_after_inactivity(window, cx);
                                })?;
                            }
                        }
                    }
                    .await;
                }
                smol::Timer::after(Duration::from_secs(3)).await;
            }
        }));
    }
}
