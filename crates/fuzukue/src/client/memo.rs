use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget, Memo, Request, Response};
use gpui_kit::{
    component::{
        input::{InputEvent, Textarea, TextareaState},
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    AnyElement, Context, Entity, Focusable as _, Subscription, Window,
};

use super::{tabs::tab_command, unexpected, Client, research::{recent::{lookup_position, Place, Spot}, Resource}};
use sha2::{Digest, Sha256};

fn edition(memo: &Memo) -> String {
    format!("{}-{:x}", memo.revision, Sha256::digest(memo.text.as_bytes()))
}

pub(super) struct MemoEditor {
    pub(super) input: Entity<TextareaState>,
    saved: Memo,
    pub(super) saving: bool,
    retry_after_reopen: bool,
    error: Option<String>,
    _subscription: Subscription,
}

impl MemoEditor {
    pub(super) fn new(
        address: std::net::SocketAddr,
        opening: EditorTab,
        saved: Memo,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Client>,
    ) -> Self {
        let resource = Resource::Memo { id: saved.id.clone() };
        let position = lookup_position(address, &resource, &edition(&saved));
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .placeholder(locale.text("fuzukue-client-memo-content"));
            state.set_value(saved.text.clone(), window, cx);
            if let Some(Spot::Text { caret, offset, .. }) = position {
                if state.value().is_char_boundary(caret) {
                    state.move_caret_to(caret, false, cx);
                    state.set_scroll_offset(offset.point(), cx);
                }
            }
            state
        });
        let subscription = cx.subscribe_in(&input, window, move |client, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                client.save_memo(&opening.target, window, cx);
                cx.notify();
            }
        });
        Self {
            input,
            saved,
            saving: false,
            retry_after_reopen: false,
            error: None,
            _subscription: subscription,
        }
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn saved_text(&self) -> &str {
        &self.saved.text
    }

    pub(super) fn desk_place(&self, cx: &Context<Client>) -> Place {
        let state = self.input.read(cx);
        Place {
            version: edition(&self.saved),
            spot: Spot::Text { caret: state.cursor(), offset: state.scroll_offset().into(), line: None },
        }
    }

    pub(super) fn dirty(&self, cx: &Context<Client>) -> bool {
        self.input.read(cx).value().as_ref() != self.saved.text
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Client>) {
        self.input.read(cx).focus_handle(cx).focus(window, cx);
    }
}

pub(super) fn title(text: &str, locale: Locale) -> &str {
    text.lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| locale.text("fuzukue-client-untitled-memo"))
}

impl Client {
    pub(super) fn rename_memo(
        &mut self,
        opening: &EditorTab,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.tabs.iter().find(|tab| &tab.opening == opening)
            .and_then(|tab| tab.memo.as_ref()) else { return };
        let input = editor.input.clone();
        let text = input.read(cx).value();
        let body = text.find('\n').map_or("", |end| {
            let end = end - usize::from(text[..end].ends_with('\r'));
            &text[end..]
        });
        input.update(cx, |state, cx| state.set_value(format!("{title}{body}"), window, cx));
        self.save_memo(&opening.target, window, cx);
        cx.notify();
    }

    pub(super) fn resume_memo_save(&mut self, target: &EditorTabTarget, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.tab_index(target).and_then(|index| self.tabs[index].memo.as_mut()) else {
            return;
        };
        if std::mem::take(&mut editor.retry_after_reopen) {
            editor.error = None;
            self.save_memo(target, window, cx);
        }
    }

    fn save_memo(&mut self, target: &EditorTabTarget, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(target) else {
            return;
        };
        self.desk_editor_changed(index, cx);
        let tab = &mut self.tabs[index];
        let Some(editor) = tab.memo.as_mut() else {
            return;
        };
        if editor.saving || editor.error.is_some() || !editor.dirty(cx) {
            return;
        }
        editor.saving = true;
        let input = editor.input.downgrade();
        let opening = tab.opening.clone();
        let request = Request::SaveMemo {
            tab: opening.clone(),
            expected_revision: editor.saved.revision,
            text: editor.input.read(cx).value().to_string(),
        };
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let response = tab_command(address, &request).await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.tab_index(&opening.target) else {
                    return;
                };
                let reopened = this.tabs[index].opening != opening;
                let Some(editor) = this.tabs[index].memo.as_mut() else {
                    return;
                };
                if editor.input.downgrade() != input {
                    return;
                }
                editor.saving = false;
                match response {
                    Response::Memo { memo } => {
                        editor.saved = memo;
                        // The user may have typed more while this write was in flight.
                        this.save_memo(&opening.target, window, cx);
                    }
                    response => {
                        editor.retry_after_reopen = matches!(&response, Response::Error { code, .. } if code == "tab_closed");
                        editor.error = Some(unexpected(response).to_string());
                        if reopened {
                            this.resume_memo_save(&opening.target, window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn active_memo(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.local_tab_active() { return None; }
        let tab = self.tabs.get(self.active_tab?)?;
        if !matches!(tab.opening.target, EditorTabTarget::Memo { .. }) {
            return None;
        }
        let Some(editor) = &tab.memo else {
            let message = tab
                .error
                .as_deref()
                .unwrap_or_else(|| self.locale.text("fuzukue-client-memo-unavailable"));
            return Some(div().p_4().child(message.to_owned()).into_any_element());
        };
        let muted = cx.theme().muted_foreground;
        let status = editor
            .error
            .as_deref()
            .or_else(|| (editor.saving).then(|| self.locale.text("fuzukue-client-memo-saving")));
        Some(
            v_flex()
                .size_full()
                .gap_2()
                .p_4()
                .children(
                    status.map(|status| div().text_sm().text_color(muted).child(status.to_owned())),
                )
                .child(
                    super::fonts::prose_editor(Textarea::new(&editor.input)
                        .aria_label(self.locale.text("fuzukue-client-memo-content"))
                        .disabled(
                            self.closing_tab.as_ref() == Some(&tab.opening)
                                || self.close_request.is_some(),
                        )
                        .h_full(), 0.875, cx),
                )
                .into_any_element(),
        )
    }
}
