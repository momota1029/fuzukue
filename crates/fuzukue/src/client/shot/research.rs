//! Local research checks use real, isolated server storage and native harness commands.
use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{
    DocumentLocator, PermissionMode, Request, Response, ENVIRONMENT_DOCUMENT_ROOT,
};
use gpui_kit::{px, size, AsyncApp};
use std::{fs, net::SocketAddr, path::Path, process::Command};

use super::Runner;
use crate::{document_content::DocumentFile, wire};

async fn permissions(address: SocketAddr, thread: &str, mode: PermissionMode) -> Result<()> {
    let reply = wire::command(
        address,
        &Request::SetPermissionMode {
            thread_id: thread.into(),
            mode,
        },
    )
    .await?;
    ensure!(
        matches!(reply, Response::Accepted { .. }),
        "Changing fixture permissions failed: {reply:?}"
    );
    Ok(())
}

async fn todos(address: SocketAddr, thread: &str) -> Result<Vec<String>> {
    let reply = wire::command(
        address,
        &Request::WatchOpenWork {
            thread_id: thread.into(),
        },
    )
    .await?;
    let Response::OpenWork { thread_id, work } = reply else {
        anyhow::bail!("Expected work snapshot: {reply:?}");
    };
    ensure!(thread_id == thread);
    Ok(work["todos"]
        .as_array()
        .context("Missing TODO list")?
        .iter()
        .filter_map(|item| item["text"].as_str().map(str::to_owned))
        .collect())
}

impl Runner {
    async fn open_research_document(
        &self,
        address: SocketAddr,
        path: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        // Cross-corpus navigation uses the registered workspace. Method runs
        // need the absolute local environment path instead.
        let (root_id, relative_path) = if path.is_relative() {
            let Response::DocumentRoots { roots } =
                wire::command(address, &Request::ListDocumentRoots).await?
            else {
                anyhow::bail!("No research workspace");
            };
            let root = roots
                .into_iter()
                .find(|root| root.toryo_id == "fixture-toryo")
                .context("Missing research workspace")?;
            (root.root_id, path.to_str().context("Non-UTF8 fixture path")?.into())
        } else {
            (
                ENVIRONMENT_DOCUMENT_ROOT.into(),
                path.to_str().context("Non-UTF8 fixture path")?.into(),
            )
        };
        let file = DocumentFile::resolve(
            address,
            DocumentLocator {
                toryo_id: "fixture-toryo".into(),
                root_id,
                relative_path,
            },
        )
        .await?;
        self.update(cx, |client, window, cx| {
            client.open_document_id(file.id, window, cx)
        })?;
        self.wait(cx, "research tab", |client| !client.tab_busy)
            .await
    }

    pub(super) async fn verify_research(&self, cx: &mut AsyncApp) -> Result<()> {
        let root =
            std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_RESEARCH")?).canonicalize()?;
        ensure!(
            root.ends_with("research")
                && root
                    .parent()
                    .is_some_and(|path| path.join("research-server").is_dir())
                && root.join("Method/pool/toy/run-toy.md").is_file()
        );
        self.wait(cx, "research startup", |v| !v.fetching && !v.tab_busy)
            .await?;
        let address = self.update(cx, |v, w, _| {
            w.resize(size(px(1440.), px(1100.)));
            v.address
        })?;
        self.open_research_document(address, &root.join("Method/pool/toy/run-toy.md"), cx)
            .await?;
        self.wait_visible(cx, "open-method").await?;
        self.click(cx, "open-method")?;
        self.wait_visible(cx, "method-prepare-run").await?;
        self.click(cx, "method-prepare-run")?;
        self.wait_visible(cx, "method-notice").await?;
        self.assert_visible(cx, "method-confirm-run", false)?;
        self.capture(cx, "method-unbound.png")?;
        self.click(cx, "method-source")?;
        self.update(cx, |v, w, cx| v.create_thread(w, cx))?;
        self.wait(cx, "fixture conversation", |v| {
            !v.tab_busy && v.transcript.is_some() && v.selected.is_some()
        })
        .await?;
        let thread = self.update(cx, |v, _, _| v.selected.clone().unwrap())?;
        self.verify_method(&root, address, &thread, cx).await?;
        self.verify_evidence_round_trip(address, cx).await?;
        self.verify_selected_review(&root, address, &thread, cx)
            .await?;
        self.open_research_document(address, &root.join("Lantern.fuzukue-literature.json"), cx)
            .await?;
        self.verify_literature_workflow(&root, cx).await
    }

    async fn verify_method(
        &self,
        root: &Path,
        address: SocketAddr,
        thread: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let method = root.join("Method");
        let marker = method.join("implementation/called");
        let saved = method.join("runs/run-toy.json");
        self.open_research_document(address, &method.join("pool/toy/run-toy.md"), cx)
            .await?;
        self.wait_visible(cx, "open-method").await?;
        self.click(cx, "open-method")?;
        self.wait_visible(cx, "method-prepare-run").await?;
        self.click(cx, "method-prepare-run")?;
        self.wait_visible(cx, "method-confirm-run").await?;
        self.capture(cx, "method-approval.png")?;
        ensure!(
            !marker.exists() && !saved.exists(),
            "Preview executed a run"
        );
        permissions(address, thread, PermissionMode::Plan).await?;
        self.click(cx, "method-confirm-run")?;
        self.wait_visible(cx, "method-notice").await?;
        self.assert_visible(cx, "method-confirm-run", false)?;
        self.capture(cx, "method-plan-denied.png")?;
        ensure!(
            !marker.exists() && !saved.exists(),
            "Plan mode executed a run"
        );
        permissions(address, thread, PermissionMode::Confirm).await?;
        self.click(cx, "method-prepare-run")?;
        self.wait_visible(cx, "method-confirm-run").await?;
        self.click(cx, "method-confirm-run")?;
        self.wait_visible(cx, "method-saved-run-0").await?;
        self.assert_visible(cx, "method-confirm-run", false)?;
        let record = fs::read(&saved)?;
        let result: serde_json::Value = serde_json::from_slice(&record)?;
        ensure!(result["stdout"] == "result-42" && result["exit"] == 0);
        self.capture(cx, "method-saved-run.png")?;
        self.click(cx, "method-harness")?;
        self.wait_visible(cx, "open-method").await?;
        self.click(cx, "open-method")?;
        self.wait_visible(cx, "method-build-reader").await?;
        self.click(cx, "method-build-reader")?;
        self.wait_visible(cx, "method-notice").await?;
        let page = method.join("out/paper-route-only/code.html");
        ensure!(fs::read_to_string(page)?.contains("result-42"));
        ensure!(fs::read(&saved)? == record && fs::read_to_string(&marker)? == "selected");
        self.capture(cx, "method-reader.png")?;
        Ok(())
    }

    async fn verify_evidence_round_trip(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        let method = "Method/pool/toy/run-toy.md";
        let writing = "Method/Manuscript/cards/book/chapter.md";
        self.open_research_document(address, Path::new(method), cx).await?;
        // The first Method edge is the claim, the second is the manuscript
        // citing the run. Follow the manuscript's outgoing edge back to it.
        for (path, edge, button, capture) in [
            (method, "method-evidence-edge-1", "method-evidence-source", "method-to-writing.png"),
            (writing, "method-evidence-edge-0", "method-evidence-source", "writing-to-method.png"),
            (method, "method-evidence-edge-0", "method-literature-index", "method-to-literature.png"),
        ] {
            self.wait(cx, path, |v| {
                !v.tab_busy && v.active_tab.and_then(|i| v.tabs[i].document.as_ref())
                    .is_some_and(|d| d.locator.relative_path == path)
            }).await?;
            self.wait_visible(cx, "open-method").await?;
            self.click(cx, "open-method")?;
            self.wait_visible(cx, edge).await?;
            self.scroll_area_to(cx, "method-workspace", &[edge])?;
            self.click(cx, edge)?;
            self.wait_visible(cx, "method-evidence-origin").await?;
            self.wait_visible(cx, "method-evidence-edge-0").await?;
            if button == "method-literature-index" {
                self.assert_visible(cx, "method-evidence-source", false)?;
            }
            self.scroll_area_to(cx, "method-workspace", &[button])?;
            self.capture(cx, capture)?;
            self.click(cx, button)?;
        }
        self.wait_visible(cx, "literature-evidence").await
    }

    async fn verify_selected_review(
        &self,
        root: &Path,
        address: SocketAddr,
        thread: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let manifest = root.join("Lantern.fuzukue-literature.json");
        self.click(cx, "literature-evidence")?;
        self.wait_visible(cx, "evidence-node-lit:reader").await?;
        self.click(cx, "evidence-node-lit:reader")?;
        self.wait_visible(cx, "evidence-review-findings").await?;
        self.click(cx, "evidence-review-findings")?;
        self.choose_review(cx).await?;
        let source = root.join("Lantern/pool/records/survey.yaml");
        let input = fs::read_to_string(&source)?;
        ensure!(source.canonicalize()? == source && input.contains("週末に利用増"));
        let old = fs::read(&manifest)?;
        let export = || {
            Command::new(std::env::current_exe()?.with_file_name("fuzukue-server"))
                .args(["research-harness", "literature", "--root"])
                .arg(root.join("Lantern"))
                .args(["export", "--method", "method=Method", "--writing", "writing=Method/Manuscript"])
                .output()
        };
        fs::write(&source, "unfinished")?;
        ensure!(
            !export()?.status.success() && fs::read(&manifest)? == old,
            "Failed export replaced the last edition"
        );
        self.capture(cx, "literature-review-preserved.png")?;
        fs::write(
            &source,
            input.replace("週末に利用増", "週末の利用記録を訂正"),
        )?;
        ensure!(
            export()?.status.success() && fs::read(&manifest)? != old,
            "Source revision was not published"
        );
        self.click(cx, "evidence-confirm")?;
        self.wait_visible(cx, "evidence-notice").await?;
        ensure!(
            todos(address, thread).await?.is_empty(),
            "An old generation added TODOs"
        );
        self.capture(cx, "literature-review-outdated.png")?;
        self.click(cx, "literature-refresh")?;
        self.wait_visible(cx, "literature-evidence").await?;
        self.click(cx, "literature-evidence")?;
        self.wait_visible(cx, "evidence-node-lit:waiting").await?;
        self.click(cx, "evidence-node-lit:waiting")?;
        self.wait_visible(cx, "evidence-review-unread").await?;
        self.click(cx, "evidence-review-unread")?;
        self.click(cx, "evidence-review-unread")?;
        self.scroll_area_to(
            cx,
            "literature-evidence-panel",
            &["evidence-node-lit:reader"],
        )?;
        self.click(cx, "evidence-node-lit:reader")?;
        self.wait_visible(cx, "evidence-review-stale").await?;
        self.click(cx, "evidence-review-stale")?;
        self.choose_review(cx).await?;
        self.capture(cx, "literature-review-selected.png")?;
        ensure!(todos(address, thread).await?.is_empty());
        self.click(cx, "evidence-confirm")?;
        self.wait_visible(cx, "evidence-notice").await?;
        let items = todos(address, thread).await?;
        ensure!(
            items.len() == 1 && items[0].contains("lit:reader"),
            "Unexpected review items {items:?}"
        );
        ensure!(super::posted_messages(address, thread).await?.is_empty());
        self.capture(cx, "literature-review-created.png")?;
        Ok(())
    }

    async fn choose_review(&self, cx: &mut AsyncApp) -> Result<()> {
        for id in [
            "evidence-choose-target",
            "evidence-thread-0",
            "evidence-confirm",
        ] {
            if id == "evidence-thread-0" {
                self.wait_visible(cx, id).await?;
            }
            self.scroll_area_to(cx, "literature-evidence-panel", &[id])?;
            if id != "evidence-confirm" {
                self.click(cx, id)?;
            }
        }
        Ok(())
    }
}
