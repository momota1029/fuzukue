use std::{fs, path::Path};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{EditorTab, EditorTabTarget};
use gpui_kit::AsyncApp;

use super::Runner;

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
            ensure!(
                self.update(cx, |view, _, cx| {
                    view.tabs.iter().map(|tab| &tab.opening).eq(&openings)
                        && view.tabs[0].document.as_ref().unwrap().display_name == "renamed.md"
                        && view.tabs[0]
                            .viewer
                            .as_ref()
                            .unwrap()
                            .read(cx)
                            .shot_working_source(cx)
                            .contains(DRAFT)
                        && view.tabs[1]
                            .viewer
                            .as_ref()
                            .unwrap()
                            .read(cx)
                            .shot_reference_is(&renamed)
                })?,
                "Restart failed to restore the opening, renamed file, saved contents or reference"
            );
            self.capture(cx, "07-restarted-tab.png")?;
            return Ok(());
        }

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
        self.click(cx, "toggle-document-reference")?;
        self.pick_reference_fixture(cx, path.to_owned())?;
        self.wait_reference(cx, path).await?;

        self.click(cx, "tab-0")?;
        self.click(cx, "toggle-document-source")?;
        self.key(cx, "ctrl-end")?;
        self.paste_editor(cx, &format!("\n{DRAFT}\n"))?;
        ensure!(self.update(cx, |_, _, cx| viewer
            .read(cx)
            .shot_working_source(cx)
            .contains(DRAFT))?);

        self.open_rename(cx)?;
        self.capture(cx, "01-rename-dialog.png")?;
        self.enter_rename(cx, "occupied.md")?;
        self.wait_rename_message(cx, "collision").await?;
        ensure!(fs::read_to_string(root.join("occupied.md"))? == "# Existing file\n");
        ensure!(fs::read_to_string(path)? == original);
        self.capture(cx, "02-collision.png")?;

        self.open_rename(cx)?;
        self.enter_rename(cx, "unavailable.md")?;
        self.wait_rename_message(cx, "failure").await?;
        ensure!(fs::read_to_string(path)? == original && !root.join("unavailable.md").exists());
        self.capture(cx, "03-failure.png")?;

        self.open_rename(cx)?;
        self.enter_rename(cx, "renamed.md")?;
        self.wait_rename_message(cx, "unconfirmed").await?;
        ensure!(fs::read_to_string(path)? == original && !renamed.exists());
        self.capture(cx, "04-unconfirmed.png")?;

        self.open_rename(cx)?;
        self.click(cx, "tab-rename-submit")?;
        self.wait_rename_message(cx, "pending").await?;
        ensure!(!path.exists() && fs::read_to_string(&renamed)? == original);
        self.click(cx, "save-document-source")?;
        ensure!(
            !path.exists() && fs::read_to_string(&renamed)? == original,
            "Pending rename allowed a save"
        );
        self.capture(cx, "05-interrupted.png")?;

        self.open_rename(cx)?;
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
        ensure!(fs::read_to_string(&renamed)?.contains(DRAFT) && !path.exists());

        self.click(cx, "tab-1")?;
        self.wait_reference(cx, &renamed).await?;
        self.capture(cx, "08-renamed-reference.png")?;
        self.click(cx, "search-documents")?;
        let result = format!("document-search-result:{document_id}");
        self.wait_document_button(cx, &result).await?;
        self.click(cx, "document-search-query")?;
        self.paste_editor(cx, "source.md")?;
        ensure!(
            !self.editor_element(cx, &result)?,
            "Search still finds the old name"
        );
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "renamed.md")?;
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

    async fn wait_reference(&self, cx: &mut AsyncApp, path: &Path) -> Result<()> {
        let started = std::time::Instant::now();
        while !self.update(cx, |view, _, cx| {
            view.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .shot_reference_is(path)
        })? {
            ensure!(
                started.elapsed() < std::time::Duration::from_secs(12),
                "Waiting for reference {path:?}"
            );
            smol::Timer::after(std::time::Duration::from_millis(15)).await;
        }
        Ok(())
    }

    fn open_rename(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "tab-menu-0")?;
        self.click(cx, "tab-menu-rename")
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
