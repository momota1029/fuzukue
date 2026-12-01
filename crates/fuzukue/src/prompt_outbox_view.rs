use fuzukue_proto::{ClientMsg, DurablePromptAction as Action, DurablePromptState as Receipt};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, scroll::ScrollableElement as _, v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::{div, prelude::*, px, AnyElement, ClipboardItem, Context, SharedString};

use crate::{prompt_outbox::Entry, ConnectionStatus, Workbench};

#[derive(Default)]
pub(super) struct View {
    entries: Vec<Entry>,
    pub(super) corrupt: bool,
    expanded: bool,
    shown_text: Option<String>,
    pub server_epoch: Option<u64>,
    pub sync_error: bool,
    pub notice: Option<SharedString>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Live,
    Save,
    Wait,
}

pub(super) fn route(message: &ClientMsg, paused: bool, backlog: bool, available: bool, escalation: bool) -> Route {
    if !paused && !backlog {
        return Route::Live;
    }
    if available && !escalation && matches!(message, ClientMsg::Prompt { session, .. } if !session.is_empty()) {
        return Route::Save;
    }
    Route::Wait
}

impl Workbench {
    pub(super) fn load_prompt_outbox(&mut self) {
        if let Some(outbox) = self.out.prompt_outbox() {
            match outbox.entries() {
                Ok(entries) => {
                    self.prompt_outbox.entries = entries;
                    self.prompt_outbox.corrupt = false;
                }
                Err(error) => {
                    eprintln!("Could not read local outbox: {error:#}");
                    self.prompt_outbox.corrupt = true;
                }
            }
        }
    }

    pub(super) fn prompt_input_paused(&self) -> bool {
        matches!(self.status, ConnectionStatus::ServerSwap | ConnectionStatus::Reconnecting(_))
            || self.safe_close.update_draining().unwrap_or_else(|| {
                self.self_update.status.as_ref().is_some_and(|status| status.wait.is_some())
            })
    }

    pub(super) fn prompt_outbox_backlog(&self) -> bool {
        let paused = self.prompt_input_paused();
        (paused || self.prompt_outbox.server_epoch.is_some() && !self.prompt_outbox.sync_error)
            && !self.prompt_outbox.corrupt && self.prompt_outbox.entries.iter().any(|entry| {
                entry.session == self.active && self.out.current_prompt_workspace(&self.http, entry)
                    && entry.receipt != Some(Receipt::Running)
                    && !(entry.live && matches!(entry.receipt, None | Some(Receipt::Full | Receipt::Rejected))
                        && entry.resolution.is_none() && !paused)
            })
    }

    pub(super) fn live_prompt_refused(&self) -> bool {
        self.prompt_outbox.entries.iter().any(|entry| entry.live
            && matches!(entry.receipt, Some(Receipt::Full | Receipt::Rejected))
            && self.out.current_prompt_workspace(&self.http, entry))
    }

    fn resolve_saved_prompt(&mut self, entry: &Entry, action: Action, local_only: bool, cx: &mut Context<Self>) {
        let Some(outbox) = self.out.prompt_outbox() else { return };
        self.prompt_outbox.notice = outbox.resolve(entry, action, local_only).err().map(|error| {
            eprintln!("Could not resolve saved prompt: {error:#}");
            tr!("prompt-outbox-save-failed").into()
        });
        self.load_prompt_outbox();
        let _ = self.out.send(ClientMsg::ListDurablePrompts);
        cx.notify();
    }

    pub(super) fn render_prompt_outbox(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = &self.prompt_outbox;
        let theme = cx.theme();
        let awaiting_server = self.protocol >= fuzukue_proto::DURABLE_PROMPT_PROTOCOL
            && matches!(self.status, ConnectionStatus::Connected) && state.server_epoch.is_none();
        let has_current = state.entries.iter().any(|entry| self.out.current_prompt_workspace(&self.http, entry));
        let notice = state.notice.clone().or_else(|| {
            if state.corrupt {
                Some(tr!("prompt-outbox-corrupt").into())
            } else if state.sync_error || awaiting_server && has_current {
                Some(tr!("prompt-outbox-sync-failed").into())
            } else if state.server_epoch.is_some_and(|epoch| epoch != 0) {
                Some(tr!("prompt-outbox-server-recovered").into())
            } else if has_current && matches!(self.status, ConnectionStatus::Connected)
                && self.protocol < fuzukue_proto::DURABLE_PROMPT_PROTOCOL
            {
                Some(tr!("prompt-outbox-old-server").into())
            } else {
                None
            }
        });
        let entries: Vec<_> = state.entries.iter().filter(|entry| {
            !(entry.live && entry.resolution.is_none()
                && matches!(entry.receipt, None | Some(Receipt::Queued | Receipt::Running))
                && self.out.current_prompt_workspace(&self.http, entry)
                && state.server_epoch.is_some() && !state.sync_error && !self.prompt_input_paused())
        }).collect();
        if entries.is_empty() && notice.is_none() {
            return None;
        }
        let review = entries.iter().any(|entry| {
            entry.can_retry() || !self.out.prompt_server_matches(&self.http, entry)
        });
        let header = if review {
            tr!("prompt-outbox-review-count", count = entries.len())
        } else {
            tr!("prompt-outbox-count", count = entries.len())
        };
        Some(v_flex().id("prompt-outbox-status").w_full().gap_1()
            .children(notice.map(|text| div().text_xs().text_color(theme.muted_foreground).child(text)))
            .children(state.corrupt.then(|| Button::new("prompt-outbox-recover").ghost().xsmall().self_start()
                .label(tr!("prompt-outbox-recover"))
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(outbox) = this.out.prompt_outbox() else { return };
                    this.prompt_outbox.notice = outbox.recover().err().map(|error| {
                        eprintln!("Could not recover local outbox: {error:#}");
                        tr!("prompt-outbox-save-failed").into()
                    });
                    this.load_prompt_outbox();
                    let _ = this.out.send(ClientMsg::ListDurablePrompts);
                    cx.notify();
                }))))
            .children((!entries.is_empty()).then(|| {
                Button::new("prompt-outbox-toggle").ghost().xsmall().self_start().label(header)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.prompt_outbox.expanded = !this.prompt_outbox.expanded;
                        if this.prompt_outbox.expanded {
                            let _ = this.out.send(ClientMsg::ListDurablePrompts);
                        }
                        cx.notify();
                    }))
            }))
            .children((state.expanded && !entries.is_empty()).then(|| {
                v_flex().id("prompt-outbox-entries").w_full().max_h(px(220.)).overflow_y_scrollbar().gap_1()
                    .children(entries.into_iter().map(|entry| self.saved_prompt_row(entry, cx)))
            }))
            .into_any_element())
    }

    fn saved_prompt_row(&self, entry: &Entry, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let foreign = !self.out.prompt_server_matches(&self.http, entry);
        let same_workspace = self.out.current_prompt_workspace(&self.http, entry);
        let shown = self.prompt_outbox.shown_text.as_deref() == Some(entry.id.as_str());
        let location: Option<SharedString> = if foreign {
            Some(tr!("prompt-outbox-other-server").into())
        } else if !same_workspace {
            Some(tr!("prompt-outbox-other-workspace", workspace = entry.workspace.as_str()).into())
        } else if entry.session != self.active {
            let title = self.threads.iter().find(|thread| thread.id == entry.session)
                .map(|thread| thread.title.as_str()).unwrap_or(entry.session.as_str());
            Some(tr!("prompt-outbox-other-thread", thread = title).into())
        } else {
            None
        };
        let status = match (entry.resolution, entry.receipt) {
            (Some(Action::Retry), _) => tr!("prompt-outbox-retry-pending"),
            (Some(Action::Discard), _) => tr!("prompt-outbox-discard-pending"),
            (_, Some(Receipt::Queued)) => tr!("prompt-outbox-accepted"),
            (_, Some(Receipt::Running)) => tr!("prompt-outbox-running"),
            (_, Some(Receipt::Missing | Receipt::NeedsReview)) => tr!("prompt-outbox-needs-review"),
            (_, Some(Receipt::Full)) => tr!("prompt-outbox-server-full"),
            (_, Some(Receipt::Rejected)) => tr!("prompt-outbox-rejected"),
            _ => tr!("prompt-outbox-local"),
        };
        let text = entry.text.clone();
        let copy = Button::new(format!("prompt-outbox-copy-{}", entry.id)).ghost().xsmall()
            .label(tr!("prompt-outbox-copy")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            });
        let id = entry.id.clone();
        let toggle = Button::new(format!("prompt-outbox-text-{id}")).ghost().xsmall()
            .label(if shown { tr!("prompt-outbox-hide") } else { tr!("prompt-outbox-show") })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.prompt_outbox.shown_text = if shown { None } else { Some(id.clone()) };
                cx.notify();
            }));
        let unavailable = self.prompt_outbox.sync_error
            || matches!(self.status, ConnectionStatus::Connected) && self.prompt_outbox.server_epoch.is_none();
        let retry = (!foreign && !unavailable && entry.can_retry()).then(|| {
            let entry = entry.clone();
            Button::new(format!("prompt-outbox-retry-{}", entry.id)).ghost().xsmall()
                .label(tr!("prompt-outbox-retry"))
                .on_click(cx.listener(move |this, _, _, cx| this.resolve_saved_prompt(&entry, Action::Retry, false, cx)))
        });
        let restore = ((foreign || unavailable || matches!(entry.receipt, Some(Receipt::Full | Receipt::Rejected)))
            && self.input.read(cx).value().is_empty()).then(|| {
            let text = entry.text.clone();
            Button::new(format!("prompt-outbox-restore-{}", entry.id)).ghost().xsmall()
                .label(tr!("prompt-outbox-restore"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.input.update(cx, |input, cx| {
                        if input.value().is_empty() {
                            input.set_value(text.clone(), window, cx);
                        }
                    });
                    this.record_composer_text(cx);
                    cx.notify();
                }))
        });
        let local_only = foreign || unavailable || entry.receipt == Some(Receipt::Rejected)
            || entry.resolution == Some(Action::Discard) && entry.receipt == Some(Receipt::Full);
        let discard = (local_only || entry.can_discard()).then(|| {
            let entry = entry.clone();
            Button::new(format!("prompt-outbox-discard-{}", entry.id)).ghost().xsmall()
                .label(if local_only { tr!("prompt-outbox-remove-local") } else { tr!("prompt-outbox-discard") })
                .on_click(cx.listener(move |this, _, _, cx| this.resolve_saved_prompt(&entry, Action::Discard, local_only, cx)))
        });
        let preview: String = entry.text.lines().next().unwrap_or_default().chars().take(160).collect();
        v_flex().w_full().px_2().py_1().gap_1().border_1().border_color(theme.sidebar_border).rounded(px(6.))
            .child(h_flex().flex_wrap().gap_2().text_xs().text_color(theme.muted_foreground)
                .child(status).children(location))
            .child(div().text_sm().when(!shown, |text| text.truncate())
                .child(if shown { entry.text.clone() } else { preview }))
            .child(h_flex().flex_wrap().gap_1().children(retry).children(restore).children(discard).child(toggle).child(copy))
            .into_any_element()
    }
}
