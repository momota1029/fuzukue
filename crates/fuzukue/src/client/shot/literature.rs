use anyhow::{ensure, Result};
use fuzukue_server_protocol::{
    DocumentLocator, DocumentWriteOutcome, EventBody, PermissionMode, Request, Response,
};
use gpui_kit::AsyncApp;

use super::Runner;
use crate::document_content::{write_document, DocumentFile};
use crate::wire;

impl Runner {
    pub(super) async fn verify_literature_workflow(
        &self,
        root: &std::path::Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let corpus = root.join("Lantern");
        let collection = corpus.join("collections/library");
        self.wait_visible(cx, "literature-workflows").await?;
        self.click(cx, "literature-workflows")?;
        self.wait_visible(cx, "literature-refresh").await?;
        self.click(cx, "recipe-template-reading")?;
        self.click(cx, "recipe-name")?;
        self.paste_editor(cx, "library")?;
        self.click(cx, "recipe-create")?;
        self.wait_visible(cx, "recipe-preview").await?;
        ensure!(corpus.join("workflows/library.toml").is_file());
        self.click(cx, "recipe-preview")?;
        self.wait_visible(cx, "recipe-save").await?;
        ensure!(!collection.exists(), "A preview created a collection");
        self.capture(cx, "literature-workflow.png")?;
        self.click(cx, "recipe-save")?;
        self.wait_visible(cx, "recipe-open").await?;
        let files = std::fs::read_dir(&collection)?
            .collect::<std::io::Result<Vec<_>>>()?;
        ensure!(files.len() == 1);
        let contents = std::fs::read_to_string(files[0].path())?;
        ensure!(contents.contains("reader") && contents.contains("survey"));
        self.capture(cx, "literature-workflow-saved.png")?;
        self.click(cx, "recipe-history")?;
        self.wait_visible(cx, "recipe-run-0").await?;
        self.click(cx, "recipe-diff-0")?;
        self.wait_visible(cx, "recipe-diff").await?;
        self.capture(cx, "literature-workflow-diff.png")?;
        // Simulate a saved edit to this fixture's recipe. Inspect the grouped
        // consultation without ever submitting a model request.
        std::fs::write(
            corpus.join("workflows/library.toml"),
            "version=1\n[[steps]]\nid='read'\nop='select'\nids=['lit:reader']\n\
             [[steps]]\nid='pick'\nop='review'\nfrom='read'\ntask='読書会の参考資料を選ぶ'\n",
        )?;
        self.click(cx, "recipe-preview")?;
        self.wait_visible(cx, "recipe-advice").await?;
        self.assert_visible(cx, "recipe-save", false)?;
        self.click(cx, "recipe-advice")?;
        self.wait_visible(cx, "recipe-send-advice").await?;
        self.capture(cx, "literature-workflow-choice.png")?;
        self.click(cx, "recipe-advice")?;
        self.click(cx, "recipe-pick-0-0")?;
        self.click(cx, "recipe-decide-0")?;
        self.wait_visible(cx, "recipe-save").await?;
        ensure!(std::fs::read_dir(collection)?.count() == 1);
        Ok(())
    }

    pub(super) async fn verify_literature(&self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |_, window, _| {
            window.resize(gpui_kit::size(gpui_kit::px(1440.), gpui_kit::px(960.)))
        })?;
        self.wait(cx, "Files startup", |view| !view.fetching && !view.tab_busy)
            .await?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        let index = "files-main-row-Lantern.fuzukue-literature.json";
        self.wait_visible(cx, index).await?;
        self.click(cx, index)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "literature-search").await?;
        self.click(cx, "literature-search")?;
        self.paste_editor(cx, "巡回図書館")?;
        self.click(cx, "literature-conflict")?;
        self.click(cx, "literature-stale")?;
        self.wait_visible(cx, "literature-row-0").await?;
        self.click(cx, "literature-row-0")?;
        self.wait_visible(cx, "literature-claim-body").await?;
        self.wait_visible(cx, "literature-evidence-0-0-source")
            .await?;
        self.wait_visible(cx, "literature-evidence-1-0-source")
            .await?;
        self.capture(cx, "literature-compare.png")?;
        self.click(cx, "literature-evidence-0-0-original-0")?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.capture(cx, "literature-original.png")?;
        self.click(cx, "files-right-preview-close")?;
        self.verify_passage_workflow(cx).await?;
        self.click(cx, "literature-evidence")?;
        self.click(cx, "literature-search")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "writing:chapter")?;
        self.wait_visible(cx, "evidence-node-writing:chapter").await?;
        self.click(cx, "evidence-node-writing:chapter")?;
        self.wait_visible(cx, "evidence-link-0").await?;
        self.capture(cx, "literature-evidence-trace.png")?;
        self.click(cx, "evidence-link-0")?;
        self.wait_visible(cx, "evidence-card").await?;
        self.wait_visible(cx, "evidence-link-5").await?;
        self.click(cx, "evidence-link-5")?;
        self.wait_visible(cx, "evidence-review-impact").await?;
        self.click(cx, "evidence-review-impact")?;
        self.scroll_area_to(cx, "literature-evidence-panel", &["evidence-choose-target"])?;
        self.click(cx, "evidence-choose-target")?;
        self.scroll_area_to(cx, "literature-evidence-panel", &["evidence-thread-0"])?;
        self.click(cx, "evidence-thread-0")?;
        self.scroll_area_to(cx, "literature-evidence-panel", &["evidence-confirm"])?;
        self.capture(cx, "literature-review-todos.png")?;
        self.click(cx, "literature-evidence")?;
        self.click(cx, "literature-search")?;
        self.key(cx, "ctrl-a")?;
        self.key(cx, "backspace")?;
        self.click(cx, "literature-gaps")?;
        self.wait_visible(cx, "literature-row-1").await?;
        self.click(cx, "literature-row-1")?;
        self.wait_visible(cx, "literature-claim-body").await?;
        self.capture(cx, "literature-gaps.png")?;
        self.click(cx, "literature-sources")?;
        self.wait_visible(cx, "literature-row-2").await?;
        self.click(cx, "literature-row-2")?;
        self.wait_visible(cx, "literature-detail-source").await?;
        self.click(cx, "literature-detail-source")?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.click(cx, "files-right-preview-close")?;
        self.click(cx, "literature-records")?;
        self.wait_visible(cx, "literature-row-4").await?;
        self.click(cx, "literature-refresh")?;
        self.wait_visible(cx, "literature-row-4").await?;
        self.click(cx, "literature-navigation")?;
        self.wait_visible(cx, "literature-graph").await?;
        self.capture(cx, "literature-map.png")?;
        self.click(cx, "literature-graph-node-1")?;
        self.click(cx, "literature-map-filter")?;
        self.wait_visible(cx, "literature-row-4").await?;
        self.assert_visible(cx, "literature-row-6", false)?;
        self.click(cx, "literature-map-region-0")?;
        self.wait_visible(cx, "literature-clear-map").await?;
        self.click(cx, "literature-clear-map")?;
        self.click(cx, "literature-tags")?;
        self.click(cx, "literature-tag-0-0")?;
        self.wait_visible(cx, "literature-row-6").await?;
        self.assert_visible(cx, "literature-row-4", false)?;
        self.click(cx, "literature-tag-0-0")?;
        self.click(cx, "literature-tags")?;
        self.click(cx, "literature-route-0")?;
        self.wait_visible(cx, "literature-read-section-0").await?;
        self.click(cx, "literature-read-section-0")?;
        self.click(cx, "literature-read-sections")?;
        self.wait_visible(cx, "literature-reading-tab").await?;
        self.capture(cx, "literature-reading.png")?;
        self.click(cx, "literature-reading-close")?;
        self.click(cx, "literature-gaps")?;
        self.click(cx, "literature-row-1")?;
        self.wait_visible(cx, "literature-claim-body").await?;
        self.select_literature_fixture_range(cx)?;
        self.scroll_area_to(cx, "literature-detail", &["literature-read-selection"])?;
        self.click(cx, "literature-read-selection")?;
        self.wait_visible(cx, "literature-reading-tab").await?;
        Ok(())
    }

    async fn verify_passage_workflow(&self, cx: &mut AsyncApp) -> Result<()> {
        let address = self.update(cx, |client, _, _| client.address)?;
        let Response::Threads { threads: before } =
            wire::command(address, &Request::ListThreads).await?
        else {
            anyhow::bail!("Could not list fixture conversations");
        };
        let card = DocumentFile::resolve(
            address,
            DocumentLocator {
                toryo_id: "fixture-toryo".into(),
                root_id: "documents".into(),
                relative_path: "Lantern/pool/claims/reader.md".into(),
            },
        )
        .await?;
        let original = card.read_text(address).await?;
        for (draft, note) in [
            ("literature-draft-research", "Fixture research note"),
            ("literature-draft-review", "Fixture independent review note"),
        ] {
            self.select_literature_fixture_range(cx)?;
            self.scroll_area_to(cx, "literature-detail", &[draft])?;
            self.click(cx, draft)?;
            self.wait_visible(cx, "literature-draft-input").await?;
            self.scroll_area_to(cx, "literature-detail", &["literature-draft-input"])?;
            self.click(cx, "literature-draft-input")?;
            self.paste_editor(cx, note)?;
            self.select_literature_fixture_range(cx)?;
            self.scroll_area_to(cx, "literature-detail", &[draft])?;
            self.click(cx, draft)?;
            self.scroll_area_to(cx, "literature-detail", &["literature-send"])?;
            self.capture(
                cx,
                if draft == "literature-draft-research" {
                    "literature-research-draft.png"
                } else {
                    "literature-review-draft.png"
                },
            )?;
            let Response::Threads { threads } =
                wire::command(address, &Request::ListThreads).await?
            else {
                anyhow::bail!("Could not inspect draft state");
            };
            ensure!(
                threads.len() == before.len() + usize::from(draft == "literature-draft-review"),
                "Draft preparation posted or created a conversation"
            );
            self.click(cx, "literature-send")?;
            self.wait_visible(cx, "literature-open-result").await?;
            if draft == "literature-draft-research" {
                self.preview_literature_proposal(cx)?;
                let locale = self.update(cx, |client, _, _| client.locale)?;
                let manual = format!("{}\nConcurrent fixture edit.\n", original.text);
                let saved = write_document(
                    address,
                    &card.id,
                    original.revision.clone(),
                    manual.clone(),
                    locale,
                )
                .await
                .map_err(anyhow::Error::msg)?;
                let DocumentWriteOutcome::Saved { revision, .. } = saved else {
                    anyhow::bail!("Could not prepare concurrent fixture edit");
                };
                self.click(cx, "literature-accept")?;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !self.update(cx, |view, _, cx| {
                    view.active_literature()
                        .is_some_and(|literature| literature.read(cx).passage_conflict_visible())
                })? {
                    ensure!(
                        std::time::Instant::now() < deadline,
                        "The stale proposal did not report a revision conflict"
                    );
                    smol::Timer::after(std::time::Duration::from_millis(25)).await;
                }
                ensure!(
                    card.read_text(address).await?.text == manual,
                    "Conflicting proposal overwrote the file"
                );
                ensure!(
                    matches!(
                        write_document(address, &card.id, revision, original.text.clone(), locale)
                            .await,
                        Ok(DocumentWriteOutcome::Saved { .. })
                    ),
                    "Could not reset the concurrent fixture edit"
                );
            }
        }
        let Response::Threads { threads } = wire::command(address, &Request::ListThreads).await?
        else {
            anyhow::bail!("Could not list passage conversations");
        };
        let mut messages = Vec::new();
        for summary in threads
            .iter()
            .filter(|thread| before.iter().all(|old| old.id != thread.id))
        {
            let Response::Thread { thread } = wire::command(
                address,
                &Request::GetThread {
                    thread_id: summary.id.clone(),
                },
            )
            .await?
            else {
                anyhow::bail!("Could not read passage conversation");
            };
            ensure!(thread.permission_mode == PermissionMode::Plan);
            for event in thread.events {
                if let EventBody::UserMessage {
                    text, attachments, ..
                } = event.body
                {
                    ensure!(attachments.is_empty());
                    ensure!(text.contains(r#""passage":"雨の日""#));
                    ensure!(!text.contains("の週末に利用が増える。"));
                    messages.push(text);
                }
            }
        }
        ensure!(messages.len() == 2);
        ensure!(messages
            .iter()
            .any(|text| text.contains("Fixture research note")
                && !text.contains("Fixture independent review note")));
        ensure!(messages
            .iter()
            .any(|text| text.contains("Fixture independent review note")
                && !text.contains("Fixture research note")));

        self.preview_literature_proposal(cx)?;
        self.capture(cx, "literature-proposal-diff.png")?;
        ensure!(
            card.read_text(address).await? == original,
            "Preview wrote the claim card"
        );
        self.click(cx, "literature-reject")?;
        self.wait_visible(cx, "literature-preview").await?;
        ensure!(
            card.read_text(address).await? == original,
            "Rejection wrote the claim card"
        );
        self.preview_literature_proposal(cx)?;
        self.click(cx, "literature-accept")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let expected = original.text.replacen("雨の日", "晴れの日", 1);
        while card.read_text(address).await?.text != expected {
            ensure!(
                std::time::Instant::now() < deadline,
                "Acceptance did not save the selected range"
            );
            smol::Timer::after(std::time::Duration::from_millis(25)).await;
        }
        self.click(cx, "literature-refresh")?;
        self.wait_visible(cx, "literature-row-0").await?;
        self.assert_visible(cx, "literature-send", false)?;
        self.click(cx, "literature-row-0")?;
        self.wait_visible(cx, "literature-claim-body").await?;
        self.select_literature_fixture_range(cx)?;
        self.scroll_area_to(cx, "literature-detail", &["literature-draft-review"])?;
        self.click(cx, "literature-draft-review")?;
        self.wait_visible(cx, "literature-workflow-status").await?;
        self.assert_visible(cx, "literature-send", false)?;
        Ok(())
    }

    fn select_literature_fixture_range(&self, cx: &mut AsyncApp) -> Result<()> {
        self.scroll_area_to(cx, "literature-detail", &["literature-claim-body"])?;
        self.click(cx, "literature-claim-body")?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..3 {
            self.key(cx, "shift-right")?;
        }
        Ok(())
    }

    fn preview_literature_proposal(&self, cx: &mut AsyncApp) -> Result<()> {
        self.scroll_area_to(cx, "literature-detail", &["literature-replacement-input"])?;
        self.click(cx, "literature-replacement-input")?;
        self.paste_editor(cx, "晴れの日")?;
        self.scroll_area_to(cx, "literature-detail", &["literature-preview"])?;
        self.click(cx, "literature-preview")?;
        self.scroll_area_to(
            cx,
            "literature-detail",
            &["literature-reject", "literature-accept"],
        )
    }
}
