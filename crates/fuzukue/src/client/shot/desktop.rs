//! Exercise the same controls on either revision, using shot.sh's isolated
//! Files fixture. Only the new controls and restoration checks require "after".
use super::*;

impl Runner {
    pub(super) async fn verify_desktop(&self, stage: &str, cx: &mut AsyncApp) -> Result<()> {
        ensure!(matches!(stage, "before" | "after"));
        let after = stage == "after";
        self.wait(cx, "desktop startup", |v| v.tabs_available())
            .await?;
        self.resize_scenario(cx, 1280., 900.).await?;
        self.tap(cx, "title-add")?;
        self.wait_visible(cx, "new-thread").await?;
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "menu",
            &[
                "new-thread",
                "open-file",
                "workspace-folders",
                "browse-workspace",
            ],
        )
        .await?;
        self.tap(cx, "new-thread")?;
        self.wait(cx, "new chat", |v| {
            v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        let (chat, input) = self.update(cx, |v, w, cx| {
            let chat = v.selected.clone().unwrap();
            let input = v.drafts[&chat].input.clone();
            input.read(cx).focus_handle(cx).focus(w, cx);
            (chat, input)
        })?;
        self.paste_editor(cx, "Unsent observations")?;
        let draft = |cx: &mut AsyncApp| -> Result<()> {
            ensure!(
                self.update(cx, |v, w, cx| v.selected.as_ref() == Some(&chat)
                    && input.read(cx).value() == "Unsent observations"
                    && (!after || input.read(cx).focus_handle(cx).is_focused(w)))?,
                "Lost draft or composer focus"
            );
            Ok(())
        };
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "chat",
            &["send", "chat-settings"],
        )
        .await?;
        self.tap(cx, "chat-settings")?;
        self.wait_visible(cx, "permission-mode").await?;
        self.wait_visible(cx, "chat-model-front-model").await?;
        // The legacy settings panels extend into the window frame at 420 px.
        // Capture those baselines too, enforce containment on the revised panels.
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "scope",
            if after { &["permission-mode"] } else { &[] },
        )
        .await?;
        if after {
            self.tap(cx, "chat-settings-back")?;
        } else {
            self.key(cx, "escape")?;
        }
        draft(cx)?;
        self.tap(cx, "title-settings")?;
        self.wait_visible(cx, "default-permission-mode").await?;
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "settings",
            if after {
                &["default-permission-mode", "save-active-job-limit"]
            } else {
                &[]
            },
        )
        .await?;
        self.key(cx, "escape")?;
        draft(cx)?;
        self.key(cx, "ctrl-k")?;
        self.wait(cx, "search results", |v| {
            !v.sidebar_search.loading && v.tabs_available()
        })
        .await?;
        let row = format!("thread-{chat}");
        self.wait_visible(cx, &row).await?;
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "search",
            &[&row, "open-document"],
        )
        .await?;
        self.paste_editor(cx, "absent-94851")?;
        self.assert_visible(cx, &row, false)?;
        entry_variants(cx, self.handle, &self.output, "empty", &[]).await?;
        self.update(cx, |v, _, cx| {
            v.sidebar_search.error = Some("Synthetic fixture offline".into());
            cx.notify();
        })?;
        entry_variants(cx, self.handle, &self.output, "error", &[]).await?;
        if after {
            self.tap(cx, "search-retry")?;
            self.wait(cx, "search retry", |v| {
                !v.sidebar_search.loading && v.sidebar_search.error.is_none() && v.tabs_available()
            })
            .await?;
            self.key(cx, "escape")?;
            draft(cx)?;
            self.tap(cx, "search-tabs")?;
            self.tap(cx, "search-back")?;
            draft(cx)?;
            self.resize_scenario(cx, 420., 900.).await?;
            self.tap(cx, "title-add")?;
            self.tap(cx, "add-settings")?;
            self.wait_visible(cx, "global-settings-content").await?;
            self.key(cx, "escape")?;
            draft(cx)?;
            self.resize_scenario(cx, 1280., 900.).await?;
        } else {
            self.key(cx, "ctrl-k")?;
        }
        self.tap(cx, "title-add")?;
        self.tap(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "roots",
            &["files-main-root-0"],
        )
        .await?;
        self.tap(cx, "files-main-root-0")?;
        let folder = format!(
            "files-main-row-{}",
            std::env::var("FUZUKUE_SHOT_FILES_DIR")?
        );
        self.wait_visible(cx, &folder).await?;
        self.tap(cx, &folder)?;
        let file = "files-main-row-field-notes2.txt";
        self.wait_visible(cx, file).await?;
        self.click(cx, file)?;
        self.key(cx, "up")?;
        self.key(cx, "down")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        entry_variants(
            cx,
            self.handle,
            &self.output,
            "listing",
            &[file, "files-main-back"],
        )
        .await?;
        let files = self
            .update(cx, |v, _, _| v.files_panes.main().cloned())?
            .context("Files tab")?;
        let state = self.update(cx, |_, _, cx| files.read(cx).shot_state())?;
        ensure!(state.1.is_some());
        self.key(cx, "ctrl-shift-h")?;
        self.wait_visible(cx, "desk-heading").await?;
        self.key(cx, "ctrl-tab")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        ensure!(self.update(cx, |v, _, cx| v.files_panes.active
            == Some(files.entity_id())
            && files.read(cx).shot_state() == state)?);
        if after {
            self.tap(cx, "files-main-preview-close")?;
            self.tap(cx, "files-main-row-Archive")?;
            self.wait_visible(cx, "files-main-status-back").await?;
            entry_variants(
                cx,
                self.handle,
                &self.output,
                "folder-empty",
                &["files-main-status-back", "files-main-retry-list"],
            )
            .await?;
            self.tap(cx, "files-main-status-back")?;
            self.wait_visible(cx, file).await?;
            self.click(cx, "files-main-path")?;
            self.key(cx, "ctrl-a")?;
            let root = std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?;
            self.paste_editor(cx, &format!("{root}/missing-folder"))?;
            self.tap(cx, "files-main-go")?;
            self.wait_visible(cx, "files-main-retry-list").await?;
            entry_variants(
                cx,
                self.handle,
                &self.output,
                "folder-error",
                &["files-main-status-back", "files-main-retry-list"],
            )
            .await?;
            self.tap(cx, "files-main-status-back")?;
            self.wait_visible(cx, file).await?;
        }
        self.key(cx, "ctrl-tab")?;
        self.wait(cx, "chat resumed", |v| {
            v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        draft(cx)?;
        if after {
            self.tap(cx, "title-add")?;
            self.tap(cx, "new-thread")?;
            self.wait(cx, "second chat", |v| {
                v.selected.as_ref().is_some_and(|id| id != &chat)
                    && v.transcript.is_some()
                    && v.tabs_available()
            })
            .await?;
            self.key(cx, "ctrl-k")?;
            self.wait(cx, "two chat results", |v| {
                !v.sidebar_search.loading && v.tabs_available()
            })
            .await?;
            self.tap(cx, "search-clear")?;
            self.wait_visible(cx, &row).await?;
            self.capture(cx, "workspace-chats.png")?;
            let index = self
                .update(cx, |v, _, _| v.threads.iter().position(|t| t.id == chat))?
                .context("Original chat")?;
            self.key(cx, "down")?;
            if index == 0 {
                self.key(cx, "up")?;
            }
            self.key(cx, "enter")?;
            self.wait(cx, "original chat selected", |v| {
                !v.sidebar_search.visible
                    && v.selected.as_ref() == Some(&chat)
                    && v.transcript.is_some()
            })
            .await?;
            draft(cx)?;
            self.verify_chat_position(cx, &chat).await?;
            draft(cx)?;
        }
        Ok(())
    }

    // Model an older slice of the same conversation becoming available while
    // away. No messages are sent to the fixture or a model.
    async fn verify_chat_position(&self, cx: &mut AsyncApp, chat: &str) -> Result<()> {
        use fuzukue_server_protocol::{Event, Thread, ThreadPage};
        let history = |first| Thread {
            id: chat.into(),
            title: "Observations".into(),
            active: false,
            pending: None,
            permission_mode: Default::default(),
            events: (first..=80)
                .map(|cursor| Event {
                    cursor,
                    body: EventBody::UserMessage {
                        client_request_id: format!("fixture-{cursor}"),
                        text: format!("Observation {cursor}"),
                        attachments: vec![],
                        regenerates: None,
                    },
                })
                .collect(),
        };
        let opening = self.update(cx, |v, w, cx| {
            let opening = v.selected_opening.clone().unwrap();
            v.install_replay_snapshot(&opening, &history(21), w, cx);
            v.scroll.scroll_to(gpui_kit::ListOffset {
                item_ix: 12,
                offset_in_item: px(6.),
            });
            opening
        })?;
        self.capture(cx, "workspace-reading.png")?;
        let anchor = |v: &Client| {
            let top = v.scroll.logical_scroll_top();
            let line = &v.transcript.as_ref().unwrap().lines[top.item_ix];
            (line.cursor, top.offset_in_item)
        };
        let before = self.update(cx, |v, _, _| anchor(v))?;
        ensure!(
            before == (33, px(6.)),
            "Unexpected reading position {before:?}"
        );
        self.tap(cx, "title-settings")?;
        self.wait_visible(cx, "global-settings-content").await?;
        self.key(cx, "escape")?;
        self.update(cx, |v, w, cx| -> Result<()> {
            ensure!(anchor(v) == before, "Settings moved the reader");
            v.clear_conversation();
            let page = ThreadPage {
                thread: history(1),
                older: None,
                worker_context: vec![],
                unopened_documents: vec![],
                confirmed_post: None,
            };
            v.select(chat.to_owned(), opening, Some(page), w, cx);
            ensure!(anchor(v) == before, "Lost chat position on return");
            Ok(())
        })?
    }
}
