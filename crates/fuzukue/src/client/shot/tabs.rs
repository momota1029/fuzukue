use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{AsyncApp, ClipboardItem};

use super::{rows_match, seed, Role, Runner};

impl Runner {
    pub(super) async fn verify_tabs(
        &self,
        address: SocketAddr,
        startup_document: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let original = fs::read_to_string(startup_document)?;
        let fixtures = tempfile::tempdir()?;
        let alias = fixtures.path().join("alias.md");
        symlink(startup_document, &alias)?;
        let notes = fixtures.path().join("local-notes.md");
        fs::write(&notes, "# Local notes\n\nOpened from the file picker.\n")?;

        self.wait(cx, "startup document tab", |view| {
            !view.fetching && view.active_tab == Some(0) && view.tabs.len() == 1
        })
        .await?;
        let document_viewer = self
            .update(cx, |view, _, _| view.tabs[0].viewer.clone())?
            .context("Startup argument did not open an editor tab")?;
        let first = seed(address, "Protocol notes", "Keep the conversation draft.").await?;
        let second = seed(
            address,
            "Design review",
            "Open the document next to this conversation.",
        )
        .await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "fixture conversation list", |view| {
            !view.fetching && view.threads.len() == 2 && view.active_tab == Some(0)
        })
        .await?;

        self.click(cx, &format!("thread-{first}"))?;
        self.wait(cx, "first conversation tab", |view| {
            view.active_tab == Some(1)
                && rows_match(
                    view,
                    &first,
                    &[
                        (Role::User, "Keep the conversation draft."),
                        (Role::Reply, "Fixture reply: Keep the conversation draft."),
                    ],
                )
        })
        .await?;
        self.update(cx, |view, window, cx| {
            view.drafts[&first].input.update(cx, |input, cx| {
                input.set_value("Unsent conversation draft", window, cx);
            });
        })?;
        self.click(cx, &format!("thread-{second}"))?;
        self.wait(cx, "second conversation tab", |view| {
            view.active_tab == Some(2)
                && rows_match(
                    view,
                    &second,
                    &[
                        (Role::User, "Open the document next to this conversation."),
                        (
                            Role::Reply,
                            "Fixture reply: Open the document next to this conversation.",
                        ),
                    ],
                )
        })
        .await?;
        self.click(cx, &format!("thread-{first}"))?;
        ensure!(
            self.update(cx, |view, _, _| {
                view.active_tab == Some(1) && view.tabs.len() == 3
            })?,
            "Reopening a conversation created a duplicate"
        );
        self.click(cx, "tab-0")?;
        self.capture(cx, "stage1-document-tab.png")?;

        self.click(cx, "edit-intro")?;
        self.key(cx, "down")?;
        self.key(cx, "end")?;
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(" (draft)".into()));
        })?;
        self.key(cx, "ctrl-v")?;
        ensure!(
            self.update(cx, |_, _, cx| document_viewer
                .read(cx)
                .has_unsaved_changes(cx))?,
            "The editor did not receive the draft"
        );
        self.click(cx, "tab-2")?;
        ensure!(
            self.update(cx, |view, _, cx| !view.window_can_close(cx))?,
            "Window close would discard a draft in a background tab"
        );
        self.click(cx, "keep-editing")?;

        self.pick_file(cx, Some(alias))?;
        self.wait(cx, "canonical alias focuses the existing tab", |view| {
            view.active_tab == Some(0) && view.tabs.len() == 3
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0].viewer.as_ref() == Some(&document_viewer)
                    && document_viewer.read(cx).has_unsaved_changes(cx)
            })?,
            "Opening an alias replaced the existing editor or its draft"
        );

        self.click(cx, "close-tab-0")?;
        self.capture(cx, "stage1-unsaved-close.png")?;
        self.click(cx, "keep-editing")?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs.len() == 3 && document_viewer.read(cx).has_unsaved_changes(cx)
            })?,
            "Canceling close lost the document draft"
        );
        self.click(cx, "close-tab-0")?;
        self.click(cx, "discard-and-close")?;
        ensure!(
            self.update(cx, |view, _, _| view.tabs.len() == 2)?,
            "Document tab stayed open"
        );
        ensure!(
            fs::read_to_string(startup_document)? == original,
            "Discard modified the file"
        );

        // Close the first conversation. The shortcut should restore it before the document.
        self.click(cx, "close-tab-0")?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "last-closed conversation restored", |view| {
            view.tabs.len() == 2
                && rows_match(
                    view,
                    &first,
                    &[
                        (Role::User, "Keep the conversation draft."),
                        (Role::Reply, "Fixture reply: Keep the conversation draft."),
                    ],
                )
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.drafts[&first].input.read(cx).value().as_ref() == "Unsent conversation draft"
            })?,
            "Restoring a conversation lost its draft"
        );
        self.capture(cx, "stage1-conversation-restored.png")?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "document restored next", |view| {
            view.tabs.len() == 3 && view.active_tab == Some(0)
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0].viewer.as_ref().is_some_and(|viewer| {
                    viewer != &document_viewer && !viewer.read(cx).has_unsaved_changes(cx)
                })
            })?,
            "Restoring a discarded document resurrected its draft"
        );

        self.pick_file(cx, Some(notes))?;
        self.wait(cx, "new file picker document", |view| {
            view.tabs.len() == 4 && view.active_tab == Some(3) && view.tabs[3].viewer.is_some()
        })
        .await?;
        self.capture(cx, "stage1-file-picker-opened.png")?;

        self.pick_file(cx, Some(fixtures.path().join("missing.md")))?;
        self.wait(
            cx,
            "missing file reported without replacing the editor",
            |view| {
                view.document_error.is_some() && view.tabs.len() == 4 && view.active_tab == Some(3)
            },
        )
        .await?;
        self.click(cx, "dismiss-document-error")?;
        self.pick_file(cx, None)?;
        ensure!(
            self.update(cx, |view, _, _| {
                view.shot_document_selection.is_none() && view.tabs.len() == 4
            })?,
            "Canceling the file picker changed the tab list"
        );
        Ok(())
    }

    pub(super) fn pick_file(&self, cx: &mut AsyncApp, path: Option<PathBuf>) -> Result<()> {
        // Xvfb does not run a desktop portal. Reply to GPUI's file selection
        // channel and exercise the same callback as the native dialog.
        let (reply, selection) = futures::channel::oneshot::channel();
        self.update(cx, |view, _, _| {
            view.shot_document_selection = Some(selection)
        })?;
        self.click(cx, "open-document")?;
        ensure!(
            reply.send(Ok(path.map(|path| vec![path]))).is_ok(),
            "File picker dropped its response"
        );
        Ok(())
    }
}
