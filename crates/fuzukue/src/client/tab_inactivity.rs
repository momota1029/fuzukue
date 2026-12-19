use std::{
    net::SocketAddr,
    pin::pin,
    time::{Duration, Instant},
};

use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabProtection, EditorTabTarget, Request, Response};
use gpui_kit::{AppContext as _, Context, Task, Window, component::WindowExt as _};

use super::{Client, unexpected, wire};

#[derive(Default)]
pub(super) struct TabInactivity {
    window: Option<(SocketAddr, String)>,
    task: Option<Task<()>>,
    draft_updates: Option<smol::channel::Sender<()>>,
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
    fn tab_draft_state(&self, tab: &super::tabs::Tab, cx: &Context<Self>) -> (bool, bool) {
        match &tab.opening.target {
            EditorTabTarget::Conversation { thread_id } => self.drafts.get(thread_id)
                .map(|draft| (
                    draft.followup_edit.is_some() || !draft.input.read(cx).value().is_empty() || !draft.attachments.pending.is_empty(),
                    draft.post.is_some() || draft.action_pending || draft.picking_attachments,
                ))
                .unwrap_or_default(),
            EditorTabTarget::Document { document_id } => {
                let (chat_draft, chat_sending) = self.app_chat_state(tab.viewer.as_ref(), cx);
                let command = self.document_commands.get(document_id);
                let comments = self.manuscript_comments.get(document_id);
                (
                    tab.has_unsaved_changes(cx) || chat_draft
                        || tab.viewer.as_ref().is_some_and(|v| v.read(cx).app_has_draft())
                        || comments.is_some_and(|s| s.editing())
                        || command.is_some_and(|command| !command.input.read(cx).value().is_empty()),
                    // An unresolved rename needs this tab so the user can retry it.
                    tab.is_saving(cx) || chat_sending
                        || tab.viewer.as_ref().is_some_and(|viewer| viewer.read(cx).rename_pending())
                        || comments.is_some_and(|s| s.sending)
                        || command.is_some_and(|command| command.sending),
                )
            }
            EditorTabTarget::Memo { .. } => (tab.has_unsaved_changes(cx), tab.is_saving(cx)),
        }
    }

    pub(super) fn tab_has_draft(&self, tab: &super::tabs::Tab, cx: &Context<Self>) -> bool {
        let (draft, pending_save) = self.tab_draft_state(tab, cx);
        draft || pending_save
    }

    fn draft_snapshot(&self, cx: &Context<Self>) -> Vec<EditorTabProtection> {
        self.tabs.iter().filter_map(|tab| {
            if self.closing_tab.as_ref() == Some(&tab.opening) {
                return None;
            }
            let (draft, pending_save) = self.tab_draft_state(tab, cx);
            (draft || pending_save).then(|| EditorTabProtection {
                tab: tab.opening.clone(),
                draft,
                pending_save,
            })
        }).collect()
    }

    pub(super) fn report_tab_drafts(&self) {
        if let Some(updates) = &self.inactivity.draft_updates {
            let _ = updates.try_send(());
        }
    }

    pub(super) fn record_active_tab_use(&mut self, cx: &mut Context<Self>) {
        if self.local_tab_active() { return; }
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
        let (updates, changed) = smol::channel::bounded(1);
        self.inactivity.draft_updates = Some(updates);
        let entity = cx.entity();
        cx.observe(&entity, |this, _, _| this.report_tab_drafts()).detach();
        self.inactivity.task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut startup = Some(document);
            let mut revision = 0;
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
                    let Ok(mut reported) = view.update_in(cx, |this, _, cx| this.draft_snapshot(cx)) else {
                        return;
                    };
                    if sync_drafts(address, &window_id, &mut revision, &reported).await.is_err() {
                        smol::Timer::after(Duration::from_secs(3)).await;
                        continue;
                    }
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
                            let response = {
                                // Keep the read alive across notifications so a partial frame
                                // never gets discarded when a draft update wins the race.
                                let mut receive = pin!(connection.receive());
                                loop {
                                    if let Some(response) = smol::future::race(
                                        async { Some(receive.as_mut().await) },
                                        async { let _ = changed.recv().await; None },
                                    ).await {
                                        break response?;
                                    }

                                    let current = view.update_in(cx, |this, _, cx| this.draft_snapshot(cx))?;
                                    if current != reported {
                                        let reopened = sync_drafts(address, &window_id, &mut revision, &current).await?;
                                        reported = current;
                                        if reopened {
                                            view.update_in(cx, |this, window, cx| {
                                                this.inactivity.refresh_pending = true;
                                                this.refresh_after_inactivity(window, cx);
                                            })?;
                                        }
                                    }
                                }
                            };
                            let Response::CheckEditorTabDrafts { tabs } = response else {
                                return Err(unexpected(response));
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

async fn sync_drafts(
    address: SocketAddr,
    window_id: &str,
    revision: &mut i64,
    protected: &[EditorTabProtection],
) -> Result<bool> {
    *revision += 1;
    match wire::command(address, &Request::SyncEditorTabDrafts {
        window_id: window_id.to_owned(),
        revision: *revision,
        protected: protected.to_vec(),
    }).await? {
        Response::EditorTabDraftsSynced { reopened } => Ok(reopened),
        response => Err(unexpected(response)),
    }
}
