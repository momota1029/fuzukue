use std::time::{Duration, Instant};

use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{AppContext as _, Context, FocusHandle, Task, Window, component::WindowExt as _};

use super::{Client, unexpected, wire};

#[derive(Default)]
pub(super) struct TabInactivity {
    checked: Vec<EditorTab>,
    focus: Option<(EditorTab, FocusHandle)>,
    task: Option<Task<()>>,
    pub(super) refresh_pending: bool,
}

impl Client {
    fn conversation_has_draft(&self, thread_id: &str, cx: &Context<Self>) -> bool {
        self.drafts.get(thread_id).is_some_and(|draft| {
            !draft.input.read(cx).value().is_empty()
                || draft.post.is_some()
                || draft.action_pending
                || !draft.attachments.pending.is_empty()
        })
    }

    pub(super) fn tab_has_draft(&self, tab: &super::tabs::Tab, cx: &Context<Self>) -> bool {
        match &tab.opening.target {
            EditorTabTarget::Conversation { thread_id } => {
                self.conversation_has_draft(thread_id, cx)
            }
            _ => tab.has_unsaved_changes(cx),
        }
    }

    pub(super) fn checking_tab(&self, opening: &EditorTab) -> bool {
        self.inactivity.checked.contains(opening)
    }

    pub(super) fn checking_active_tab(&self) -> bool {
        self.active_tab
            .is_some_and(|index| self.checking_tab(&self.tabs[index].opening))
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
        &mut self,
        tabs: Vec<EditorTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<EditorTab> {
        if self.tab_busy || self.close_request.is_some() || window.has_active_dialog(cx) {
            return Vec::new();
        }
        // Keep the checked editors out of the input path until the server
        // finishes. Local drafts from an older generation also hold the target.
        let clean: Vec<_> = tabs
            .into_iter()
            .filter(|opening| {
                if let EditorTabTarget::Conversation { thread_id } = &opening.target {
                    if self.conversation_has_draft(thread_id, cx) {
                        return false;
                    }
                }
                !self.tabs.iter().any(|tab| {
                    tab.opening.target == opening.target
                        && (tab.has_unsaved_changes(cx)
                            || tab.memo.as_ref().is_some_and(|memo| memo.saving)
                            || tab
                                .last_activity
                                .is_some_and(|last| last.elapsed() < Duration::from_secs(30)))
                })
            })
            .collect();
        self.inactivity.checked.clone_from(&clean);
        if self.checking_active_tab() {
            let opening = self.tabs[self.active_tab.unwrap()].opening.clone();
            self.inactivity.focus = window.focused(cx).map(|focus| (opening, focus));
            self.tab_focus.focus(window, cx);
        }
        cx.notify();
        clean
    }

    pub(super) fn finish_draft_check(
        &mut self,
        changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.inactivity.checked.clear();
        if let Some((opening, focus)) = self.inactivity.focus.take() {
            if self
                .active_tab
                .is_some_and(|index| self.tabs[index].opening == opening)
                && self.tab_focus.is_focused(window)
            {
                focus.focus(window, cx);
            }
        }
        if changed {
            self.inactivity.refresh_pending = true;
            self.refresh_after_inactivity(window, cx);
        }
        cx.notify();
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
        self.inactivity.task = Some(cx.spawn_in(window, async move |view, cx| {
            let mut startup = Some(document);
            loop {
                let session = async {
                    let mut connection =
                        wire::Connection::open(address, &Request::WatchEditorTabDrafts).await?;
                    match connection.bounded_receive().await? {
                        Response::EditorTabDraftSession => Ok(connection),
                        response => Err(unexpected(response)),
                    }
                }
                .await;

                if let Some(document) = startup.take() {
                    if view
                        .update_in(cx, |this, window, cx| {
                            this.tab_busy = false;
                            this.load_tabs(document, window, cx);
                        })
                        .is_err()
                    {
                        return;
                    }
                } else if session.is_ok()
                    && view
                        .update_in(cx, |this, window, cx| {
                            this.inactivity.refresh_pending = true;
                            this.refresh_after_inactivity(window, cx);
                        })
                        .is_err()
                {
                    return;
                }

                if let Ok(mut connection) = session {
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
                            view.update_in(cx, |this, window, cx| {
                                this.finish_draft_check(changed, window, cx)
                            })?;
                        }
                    }
                    .await;
                    if view
                        .update_in(cx, |this, window, cx| {
                            this.finish_draft_check(false, window, cx)
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                smol::Timer::after(Duration::from_secs(3)).await;
            }
        }));
    }
}
