//! Disposable server, two registered projects with identically named folders,
//! and a private connection profile. No provider requests or desktop paths.
use super::*;
use crate::appearance::{select, Appearance};
use fuzukue_server_protocol::ReferenceFolder;

pub(crate) async fn entry_variants(
    cx: &mut AsyncApp, handle: AnyWindowHandle, output: &std::path::Path, stage: &str, controls: &[&str],
) -> Result<()> {
    for (width, suffix) in [(1280., ""), (420., "-narrow")] {
        scenarios::resize_window(handle, cx, width, 900.).await?;
        for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
            cx.update_window(handle, |_, w, cx| {
                select(theme, w, cx);
                w.draw(cx).clear(cx);
            })?;
            capture(cx, handle, &output.join(format!("workspace-{stage}{suffix}-{name}.png")))?;
            cx.update_window(handle, |_, w, _| -> Result<()> {
                let padding = gpui_kit::component::window_paddings(w);
                for id in controls {
                    let b = w.shot_element_bounds(id).with_context(|| format!("Missing {stage} control {id}"))?;
                    ensure!(b.size.width >= px(44.) && b.size.height >= px(44.)
                        && b.left() >= padding.left && b.top() >= padding.top
                        && b.right() <= w.viewport_size().width - padding.right
                        && b.bottom() <= w.viewport_size().height - padding.bottom,
                        "Clipped or small {stage} control {id} at {width}: {b:?}");
                }
                Ok(())
            })??;
        }
    }
    cx.update_window(handle, |_, w, cx| select(Appearance::Light, w, cx))?;
    scenarios::resize_window(handle, cx, 1280., 900.).await
}

async fn references(address: SocketAddr) -> Result<Vec<ReferenceFolder>> {
    match wire::command(address, &Request::ListReferenceFolders).await? {
        Response::ReferenceFolders { folders } => Ok(folders),
        other => Err(unexpected(other)),
    }
}

impl Runner {
    async fn entry_shots(&self, cx: &mut AsyncApp, stage: &str, controls: &[&str]) -> Result<()> {
        entry_variants(cx, self.handle, &self.output, stage, controls).await
    }

    async fn saved_switch(&self, index: usize, cx: &mut AsyncApp) -> Result<()> {
        self.tap(cx, "title-add")?;
        self.wait_visible(cx, "workspace-folders").await?;
        self.tap(cx, "workspace-folders")?;
        let id = format!("workspace-saved-{index}");
        self.wait_visible(cx, &id).await?;
        self.scroll_area_to(cx, "document-folder-list", &[&id])?;
        self.tap(cx, &id)
    }

    pub(super) async fn verify_workspace_entry(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "workspace startup", |v| v.tabs_available()).await?;
        self.resize_scenario(cx, 1280., 900.).await?;
        self.tap(cx, "title-add")?;
        self.wait_visible(cx, "open-folder").await?;
        self.entry_shots(cx, "plus", &["workspace-folders", "open-folder", "browse-workspace"]).await?;
        self.tap(cx, "new-thread")?;
        self.wait(cx, "chat opened", |v| v.transcript.is_some() && v.tabs_available()).await?;
        let (address, chat, input) = self.update(cx, |v, w, cx| {
            let chat = v.selected.clone().unwrap();
            let input = v.drafts[&chat].input.clone();
            input.update(cx, |i, cx| i.set_value("Unsent observations", w, cx));
            input.read(cx).focus_handle(cx).focus(w, cx);
            (v.address, chat, input)
        })?;
        let draft = |cx: &mut AsyncApp| -> Result<()> {
            ensure!(self.update(cx, |v, w, cx| v.selected.as_ref() == Some(&chat)
                && input.read(cx).value() == "Unsent observations"
                && input.read(cx).focus_handle(cx).is_focused(w))?, "Lost draft or composer focus");
            Ok(())
        };
        self.key(cx, "ctrl-shift-f")?;
        self.wait_visible(cx, "document-project:survey").await?;
        self.key(cx, "escape")?;
        draft(cx)?;
        self.tap(cx, "title-main-menu")?;
        self.tap(cx, "menu-file")?;
        self.tap(cx, "add-folder")?;
        self.wait_visible(cx, "document-toryo:fixture-toryo").await?;
        self.entry_shots(cx, "add", &["document-toryo:fixture-toryo", "document-project:survey",
            "document-browser-cancel"]).await?;
        self.tap(cx, "document-browser-cancel")?;
        ensure!(references(address).await?.is_empty());

        // Keyboard-only path. Editing the absolute path invalidates the old target.
        let root = std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?;
        self.key(cx, "ctrl-shift-f")?;
        self.wait_visible(cx, "document-toryo:fixture-toryo").await?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "environment-path").await?;
        self.paste_editor(cx, &format!("{root}/missing"))?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "document-browser-retry").await?;
        self.assert_visible(cx, "confirm-reference-folder", false)?;
        self.entry_shots(cx, "error", &["document-browser-retry", "document-browser-cancel"]).await?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &root)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "confirm-reference-folder").await?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, &format!("{root}/Notes"))?;
        self.assert_visible(cx, "confirm-reference-folder", false)?;
        self.key(cx, "ctrl-enter")?;
        ensure!(references(address).await?.is_empty());
        self.key(cx, "enter")?;
        self.wait_visible(cx, "confirm-reference-folder").await?;
        self.entry_shots(cx, "target", &["document-browser-cancel", "confirm-reference-folder"]).await?;
        self.key(cx, "ctrl-enter")?;
        self.wait(cx, "reference receipt", |v| v.reference_folders.len() == 1).await?;
        draft(cx)?;
        let first = references(address).await?;
        ensure!(first.len() == 1 && first[0].path == format!("{root}/Notes"));
        self.entry_shots(cx, "saved", &["chat-files", "chat-desk", "reference-add-folder",
            "reference-folder-0", "right-pane-close"]).await?;

        // The References button opens the same flow. Re-select through the tree.
        self.wait_visible(cx, "reference-add-folder").await?;
        self.tap(cx, "reference-add-folder")?;
        self.wait_visible(cx, "workspace-saved-0").await?;
        self.tap(cx, "document-toryo:fixture-toryo")?;
        self.wait_visible(cx, "environment-path").await?;
        self.paste_editor(cx, &root)?;
        self.tap(cx, "open-environment-path")?;
        let notes = format!("document-entry:{root}/Notes");
        self.wait_visible(cx, &notes).await?;
        self.tap(cx, &notes)?;
        self.wait_visible(cx, "confirm-reference-folder").await?;
        self.entry_shots(cx, "duplicate", &["confirm-reference-folder"]).await?;
        self.tap(cx, "confirm-reference-folder")?;
        self.assert_visible(cx, "document-folder-list", false)?;
        self.click_view_item(cx, "reference-toggle")?;

        // A second workspace exposes a different Notes. Add it without hover.
        self.resize_scenario(cx, 420., 900.).await?;
        self.tap(cx, "title-add")?;
        self.wait_visible(cx, "workspace-folders").await?;
        self.tap(cx, "workspace-folders")?;
        self.wait_visible(cx, "document-project:survey").await?;
        self.tap(cx, "document-project:survey")?;
        self.wait_visible(cx, "document-entry:Notes").await?;
        self.tap(cx, "document-entry:Notes")?;
        self.wait_visible(cx, "confirm-reference-folder").await?;
        self.tap(cx, "confirm-reference-folder")?;
        self.wait(cx, "second workspace", |v| v.reference_folders.len() == 2).await?;
        let saved = references(address).await?;
        ensure!(saved.len() == 2 && saved[0] == first[0]
            && saved[1].toryo_id == "survey" && saved[1].path == "Notes");
        self.resize_scenario(cx, 1280., 900.).await?;
        self.click_view_item(cx, "reference-toggle")?;
        self.saved_switch(0, cx).await?;
        self.wait_visible(cx, "files-main-row-existing.md").await?;
        let original = self.update(cx, |v, _, _| v.files_panes.active)?.context("No first Files tab")?;
        self.key(cx, "ctrl-tab")?;
        self.wait(cx, "chat resumed", |v| v.transcript.is_some() && v.tabs_available()).await?;
        draft(cx)?;
        self.saved_switch(1, cx).await?;
        self.wait_visible(cx, "files-main-row-survey.md").await?;
        self.key(cx, "ctrl-shift-f")?;
        self.wait_visible(cx, "workspace-saved-1").await?;
        self.scroll_area_to(cx, "document-folder-list", &["workspace-saved-0", "workspace-saved-1"])?;
        self.entry_shots(cx, "folders", &["workspace-saved-0", "workspace-saved-1"]).await?;
        self.key(cx, "escape")?;
        self.saved_switch(0, cx).await?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.active == Some(original)
            && v.files_panes.tabs.len() == 2 && !v.research.active)?);
        self.key(cx, "ctrl-shift-o")?;
        self.wait_visible(cx, "workspace-query").await?;
        self.entry_shots(cx, "switch", &["workspace-result-0"]).await?;
        self.paste_editor(cx, "survey")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-row-survey.md").await?;
        self.key(cx, "ctrl-tab")?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.active == Some(original))?);

        let profile = tempfile::tempdir()?;
        let path = profile.path().join(crate::connections::FILE_NAME);
        self.update(cx, |v, _, _| v.connection_file = path.clone())?;
        let open_form = |cx: &mut AsyncApp| -> Result<()> {
            self.tap(cx, "title-main-menu")?;
            self.tap(cx, "fuzukue-client-menu-connection")?;
            self.tap(cx, "add-server-connection")
        };
        open_form(cx)?;
        self.entry_shots(cx, "server", &["cancel-server-connection", "save-server-connection"]).await?;
        self.tap(cx, "save-server-connection")?;
        self.wait_visible(cx, "connection-save-error").await?;
        self.tap(cx, "cancel-server-connection")?;
        ensure!(!path.exists(), "Cancelling wrote a connection profile");
        for name in ["Fixture", "Renamed fixture"] {
            open_form(cx)?;
            self.tap(cx, "connection-name")?;
            self.paste_editor(cx, name)?;
            self.tap(cx, "connection-address")?;
            self.paste_editor(cx, "127.0.0.1:49964")?;
            self.tap(cx, "save-server-connection")?;
            self.assert_visible(cx, "save-server-connection", false)?;
            let saved: toml::Value = toml::from_str(&std::fs::read_to_string(&path)?)?;
            let entries = saved["connections"].as_array().context("Missing saved connections")?;
            ensure!(saved.get("default").is_none() && entries.len() == 1
                && entries[0]["name"].as_str() == Some(name)
                && entries[0]["address"].as_str() == Some("127.0.0.1:49964"));
        }
        ensure!(self.update(cx, |v, _, _| v.address == address && v.files_panes.active == Some(original))?);

        self.tap(cx, "title-add")?;
        self.wait_visible(cx, "open-folder").await?;
        self.tap(cx, "open-folder")?;
        let roots = crate::document_browser::document_roots_with_legacy(address).await?;
        let project = roots.iter().position(|r| r.toryo_id == "fixture-toryo"
            && r.root_id != fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT).context("Missing project")?;
        let id = format!("folder-root-{project}");
        self.wait_visible(cx, &id).await?;
        self.tap(cx, &id)?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.tap(cx, "folder-row-1-Notes")?;
        self.wait_visible(cx, "folder-here-2").await?;
        self.entry_shots(cx, "open", &["folder-here-2"]).await?;
        self.tap(cx, "folder-here-2")?;
        self.wait(cx, "direct save and open", |v| v.reference_folders.len() == 3
            && v.files_panes.tabs.len() == 3).await?;
        self.key(cx, "ctrl-shift-h")?;
        self.wait_visible(cx, "desk-home").await?;
        self.entry_shots(cx, "desk", &[]).await
    }
}
