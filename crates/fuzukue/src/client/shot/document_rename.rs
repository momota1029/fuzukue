use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{EditorTab, EditorTabTarget};
use gpui_kit::{App, AsyncApp};

use super::Runner;
use crate::rich_document::Viewer;

const DRAFT: &str = "Draft kept through rename.";

impl Runner {
    pub(super) async fn verify_document_rename(
        &self,
        path: &Path,
        restart: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let root = path.parent().context("Missing fixture folder")?;
        let renamed = root.join("renamed.md");
        let expected_locale = std::env::var("LANGUAGE")?;
        self.wait(cx, "file tab startup", |view| {
            !view.tab_busy
                && !view.fetching
                && view.tabs.first().is_some_and(|tab| tab.viewer.is_some())
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, _| view.locale.tag())? == expected_locale,
            "The capture did not use the expected locale"
        );

        let record = root
            .parent()
            .context("Missing capture state")?
            .join("state/rename-openings.json");
        if restart {
            let openings: Vec<EditorTab> = serde_json::from_slice(&fs::read(record)?)?;
            self.wait_viewer(cx, 0, "restored file contents", |viewer, cx| {
                viewer.shot_content_ready() && viewer.shot_working_source(cx).contains(DRAFT)
            })
            .await?;
            self.wait_reference(cx, "renamed.md").await?;
            ensure!(
                self.update(cx, |view, _, _| {
                    view.tabs.iter().map(|tab| &tab.opening).eq(&openings)
                        && view.tabs[0].document.as_ref().unwrap().display_name == "renamed.md"
                })?,
                "Restart failed to restore the openings and renamed file"
            );
            self.click(cx, "tab-0")?;
            self.wait(cx, "restored file selected", |view| {
                !view.tab_busy && view.active_tab == Some(0)
            })
            .await?;
            self.capture(cx, "07-restarted-tab.png")?;
            return Ok(());
        }

        self.wait_viewer(cx, 0, "file contents", |viewer, _| viewer.shot_content_ready())
            .await?;
        let original = fs::read_to_string(path)?;
        let (opening, viewer) = self.update(cx, |view, _, _| {
            (
                view.tabs[0].opening.clone(),
                view.tabs[0].viewer.clone().unwrap(),
            )
        })?;
        let EditorTabTarget::Document { document_id } = &opening.target else {
            anyhow::bail!("Expected a document tab");
        };
        self.pick_file(cx, "reference-owner.md").await?;
        self.wait(cx, "reference owner tab", |view| {
            !view.tab_busy && view.active_tab == Some(1)
        })
        .await?;
        self.wait_viewer(cx, 1, "reference owner contents", |viewer, _| {
            viewer.shot_content_ready()
        })
        .await?;
        self.click(cx, "toggle-document-reference")?;
        self.pick_reference_file(cx, "source.md").await?;
        self.wait_reference(cx, "source.md").await?;

        self.select_file_tab(cx, 0).await?;
        self.click(cx, "toggle-document-source")?;
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, &format!("\n{DRAFT}\n"))?;
        ensure!(self.update(cx, |_, _, cx| viewer
            .read(cx)
            .shot_working_source(cx)
            .contains(DRAFT))?);

        self.open_rename(cx).await?;
        self.capture(cx, "01-rename-dialog.png")?;
        self.enter_rename(cx, "occupied.md")?;
        self.wait_rename_message(cx, "collision").await?;
        ensure!(fs::read_to_string(root.join("occupied.md"))? == "# Existing file\n");
        ensure!(fs::read_to_string(path)? == original);
        self.capture(cx, "02-collision.png")?;

        self.open_rename(cx).await?;
        self.enter_rename(cx, "unavailable.md")?;
        self.wait_rename_message(cx, "failure").await?;
        ensure!(fs::read_to_string(path)? == original && !root.join("unavailable.md").exists());
        self.capture(cx, "03-failure.png")?;

        self.open_rename(cx).await?;
        self.enter_rename(cx, "renamed.md")?;
        self.wait_rename_message(cx, "unconfirmed").await?;
        ensure!(fs::read_to_string(path)? == original && !renamed.exists());
        self.capture(cx, "04-unconfirmed.png")?;

        self.open_rename(cx).await?;
        self.click(cx, "tab-rename-submit")?;
        self.wait_rename_message(cx, "pending").await?;
        ensure!(!path.exists() && fs::read_to_string(&renamed)? == original);
        self.click(cx, "save-document-source")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                let viewer = viewer.read(cx);
                viewer.rename_pending() && !viewer.saving()
            })? && fs::read_to_string(&renamed)? == original,
            "Pending rename allowed a save"
        );
        self.capture(cx, "05-interrupted.png")?;

        self.open_rename(cx).await?;
        self.click(cx, "tab-rename-submit")?;
        self.wait_rename_message(cx, "success").await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0].opening == opening
                    && view.tabs[0].viewer.as_ref() == Some(&viewer)
                    && view.tabs[0].document.as_ref().unwrap().display_name == "renamed.md"
                    && viewer.read(cx).has_unsaved_changes(cx)
                    && viewer.read(cx).shot_working_source(cx).contains(DRAFT)
            })?,
            "Rename changed the tab opening, editor or draft"
        );
        self.capture(cx, "06-success-with-draft.png")?;

        self.click(cx, "save-document-source")?;
        self.wait_viewer(cx, 0, "saved renamed file", |viewer, cx| {
            !viewer.saving() && !viewer.has_unsaved_changes(cx)
        })
        .await?;
        ensure!(fs::read_to_string(&renamed)?.contains(DRAFT) && !path.exists());

        self.select_file_tab(cx, 1).await?;
        self.wait_reference(cx, "renamed.md").await?;
        self.capture(cx, "08-renamed-reference.png")?;
        let result = format!("document-{document_id}");
        self.search(cx, "source.md").await?;
        ensure!(
            !self.editor_element(cx, &result)?,
            "Search still finds the old name"
        );
        self.search(cx, "renamed.md").await?;
        self.wait_document_button(cx, &result).await?;
        self.capture(cx, "09-search-renamed-file.png")?;
        self.click(cx, &result)?;
        self.wait(cx, "focused original tab from search", |view| {
            !view.tab_busy
                && view.tabs.len() == 2
                && view.active_tab == Some(0)
                && view.tabs[0].opening == opening
        })
        .await?;

        let openings = self.update(cx, |view, _, _| {
            view.tabs
                .iter()
                .map(|tab| tab.opening.clone())
                .collect::<Vec<_>>()
        })?;
        fs::write(record, serde_json::to_vec(&openings)?)?;
        Ok(())
    }

    async fn wait_viewer(
        &self,
        cx: &mut AsyncApp,
        index: usize,
        description: &str,
        ready: impl Fn(&Viewer, &App) -> bool,
    ) -> Result<()> {
        let started = Instant::now();
        while !self.update(cx, |view, _, cx| {
            view.tabs
                .get(index)
                .and_then(|tab| tab.viewer.as_ref())
                .is_some_and(|viewer| ready(viewer.read(cx), cx))
        })? {
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Waiting for {description}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        Ok(())
    }

    async fn wait_reference(&self, cx: &mut AsyncApp, relative_path: &str) -> Result<()> {
        self.wait_viewer(cx, 1, relative_path, |viewer, cx| {
            viewer.shot_reference_is(relative_path, cx)
        })
        .await
    }

    async fn select_file_tab(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        self.click(cx, &format!("tab-{index}"))?;
        self.wait(cx, "file tab selected", |view| {
            !view.tab_busy && !view.fetching && view.active_tab == Some(index)
        })
        .await
    }

    async fn open_rename(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "available sidebar actions", |view| {
            !view.tab_busy && !view.fetching
        })
        .await?;
        self.click(cx, "tab-menu-0")?;
        self.wait_document_button(cx, "tab-menu-rename").await?;
        self.click(cx, "tab-menu-rename")?;
        self.wait_document_button(cx, "tab-rename-submit").await
    }

    fn enter_rename(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        self.paste_editor(cx, name)?;
        self.click(cx, "tab-rename-submit")
    }

    async fn wait_rename_message(&self, cx: &mut AsyncApp, status: &str) -> Result<()> {
        let key = format!("fuzukue-client-document-rename-{status}");
        let message = self.update(cx, |view, _, _| view.locale.text(&key))?;
        self.wait(cx, message, |view| {
            !view.tab_busy && view.document_error.as_deref() == Some(message)
        })
        .await
    }
}
