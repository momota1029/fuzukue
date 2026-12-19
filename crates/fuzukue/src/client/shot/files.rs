use anyhow::{Context as _, Result, ensure};
use fuzukue_server_protocol::{Request, Response};
use gpui_kit::{
    AppContext as _, AsyncApp, EntityId,
    component::{ActiveTheme as _, WindowExt as _},
    point, px,
};

use super::{Runner, click_at, manuscripts::mcp as sample};
use crate::{fonts, sizes::TOUCH_TARGET};

impl Runner {
    pub(super) async fn verify_folder_actions(&self, cx: &mut AsyncApp) -> Result<()> {
        if std::env::var_os("FUZUKUE_SHOT_MCP").is_some() {
            return self.verify_live_ui(cx).await;
        }
        let notes = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?).join("Notes");
        let archive = notes.join("Archive");
        self.wait(cx, "folder menu startup", |client| client.tabs_available()).await?;
        self.wait_visible(cx, "open-tabs").await?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.tabs.is_empty())?);
        self.assert_visible(cx, "sidebar-folder-menu", false)?;
        self.capture(cx, "dev-sidebar-empty.png")?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.wait_visible(cx, "new-workspace-file").await?;
        self.capture(cx, "dev-folder-menu.png")?;
        self.click(cx, "open-folder")?;
        // The single-workspace host exposes only its registered project.
        let project = if std::env::var("FUZUKUE_SHOT_TORYO_WORKSPACE").as_deref() == Ok("1") {
            "folder-root-0"
        } else {
            "folder-root-1"
        };
        self.wait_document_button(cx, project).await?;
        self.hover(cx, project)?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.assert_visible(cx, "folder-row-1-source.md", false)?;
        self.hover(cx, "folder-row-1-Notes")?;
        self.wait_visible(cx, "folder-row-2-Notes/Archive").await?;
        self.capture(cx, "dev-folder-open.png")?;
        self.click(cx, "folder-here-2")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait(cx, "saved folder overview", |client| client.files_panes.active.is_some()).await?;
        self.wait_visible(cx, "files-main-row-existing.md").await?;
        self.assert_files_title(cx, "Notes")?;
        self.click(cx, "files-main-row-existing.md")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.assert_files_title(cx, "Notes")?;
        self.click(cx, "files-main-preview-close")?;
        self.assert_files_title(cx, "Notes")?;
        // The preview records history asynchronously so it does not hold up rendering.
        let address = self.update(cx, |v, _, _| v.address)?;
        let start = std::time::Instant::now();
        loop {
            let Response::Documents { documents } = crate::wire::command(address, &Request::ListRecentDocuments).await?
            else { anyhow::bail!("Recent documents unavailable") };
            if !documents.is_empty() {
                ensure!(documents.len() == 1 && documents[0].locator.relative_path == "Notes/existing.md");
                break;
            }
            ensure!(start.elapsed().as_secs() < 5, "Files preview missing from history");
            smol::Timer::after(std::time::Duration::from_millis(20)).await;
        }
        self.click(cx, "title-add")?;
        self.hover(cx, "new-workspace-file")?;
        self.wait_visible(cx, "recent-file-3").await.context("Preview in recent files")?;
        self.assert_visible(cx, "recent-file-4", false)?;
        self.click(cx, "new-workspace-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.assert_visible(cx, "recent-file-3", false)?;
        self.key(cx, "escape")?;
        self.verify_open_file(cx).await?;
        self.verify_workspace_menu(cx).await?;
        self.click(cx, "title-add")?;
        self.wait_visible(cx, "new-workspace-file").await?;
        self.capture(cx, "dev-folder-add.png")?;
        self.click(cx, "new-workspace-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.assert_visible(cx, "folder-root-2", false)?;
        self.assert_visible(cx, "folder-here-0", false)?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.capture(cx, "dev-folder-root.png")?;
        self.hover(cx, "folder-root-0")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.assert_visible(cx, "folder-row-1-Notes/existing.md", false)?;
        self.hover(cx, "folder-row-1-Notes/Archive")?;
        self.wait_visible(cx, "folder-row-2-Notes/Archive/Drafts").await?;
        cx.update_window(self.handle, |_, window, _| {
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let root = bounds("folder-picker-0")?;
            let child = bounds("folder-picker-1")?;
            let grandchild = bounds("folder-picker-2")?;
            let anchor = bounds("title-add")?;
            ensure!(root.left() == anchor.right() && root.top() == anchor.bottom());
            ensure!(root.right() == child.left() && child.right() == grandchild.left());
            ensure!(grandchild.right() <= window.viewport_size().width - gpui_kit::component::window_paddings(window).right);
            ensure!(child.top() == bounds("folder-root-0")?.top());
            ensure!(grandchild.top() == bounds("folder-row-1-Notes/Archive")?.top());
            ensure!(bounds("folder-here-1")?.bottom() == bounds("folder-row-1-Notes/Archive")?.top());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dev-folder-new.png")?;
        self.click(cx, "folder-here-2")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait_visible(cx, "file-create-name").await?;
        self.paste_editor(cx, "existing.md")?;
        self.capture(cx, "dev-folder-name.png")?;
        self.click(cx, "file-create-submit")?;
        self.wait_visible(cx, "file-create-error").await?;
        self.capture(cx, "dev-folder-error.png")?;
        ensure!(std::fs::read_to_string(archive.join("existing.md"))? == "untouched");
        self.click(cx, "file-create-name")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "résumé.rs")?;
        self.key(cx, "enter")?;
        self.wait(cx, "new source tab", |client| !client.tab_busy && client.tabs.iter().any(|tab| {
            tab.document.as_ref().is_some_and(|doc| doc.locator.relative_path == "Notes/Archive/résumé.rs")
        })).await?;
        ensure!(std::fs::read(archive.join("résumé.rs"))?.is_empty());
        self.wait_visible(cx, "dismiss-file-notice").await?;
        self.wait_visible(cx, "document-source-editor").await?;
        self.capture(cx, "dev-folder-created.png")?;
        self.click(cx, "dismiss-file-notice")?;
        self.click(cx, "document-source-editor")?;
        self.paste_editor(cx, "fn main() {}")?;
        // Return to the same folder without replacing the unsaved editor.
        let id = self.only_files_tab(cx)?;
        self.click(cx, &format!("files-sidebar-tab-{id}"))?;
        self.wait_visible(cx, "files-main-row-existing.md").await?;
        self.assert_files_title(cx, "Notes")?;
        self.capture(cx, "dev-sidebar-folder.png")?;
        self.middle_click_folder(cx, "files-main-row-Archive")?;
        self.wait_visible(cx, "files-main-row-résumé.rs").await?;
        self.click(cx, "files-main-close")?;
        ensure!(self.only_files_tab(cx)? == id);
        self.click(cx, &format!("files-sidebar-close-{id}"))?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.tabs.is_empty())?);
        self.wait_visible(cx, "document-source-editor").await?;
        self.click(cx, "save-document-source")?;
        self.wait(cx, "source saved through Toryo", |_| {
            std::fs::read_to_string(archive.join("résumé.rs")).is_ok_and(|text| text.trim() == "fn main() {}")
        }).await?;
        self.click(cx, "title-add")?;
        self.wait_visible(cx, "open-folder").await?;
        self.click(cx, "open-folder")?;
        self.wait_document_button(cx, project).await?;
        self.tap(cx, project)?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        // Reach the workspace itself by keyboard from the main menu.
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "new-workspace-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.key(cx, "up")?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "left")?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "file-create-name").await?;
        self.paste_editor(cx, "image.png")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "dismiss-file-notice").await?;
        self.wait(cx, "new image tab", |client| !client.tab_busy && client.tabs.iter().any(|tab| {
            tab.document.as_ref().is_some_and(|doc| doc.locator.relative_path == "image.png")
        })).await?;
        ensure!(std::fs::read(notes.parent().unwrap().join("image.png"))?.is_empty());
        self.capture(cx, "dev-folder-uneditable.png")?;
        self.verify_desk_paper(cx).await?;
        Ok(())
    }

    fn only_files_tab(&self, cx: &mut AsyncApp) -> Result<EntityId> {
        self.update(cx, |v, _, _| {
            let [tab] = v.files_panes.tabs.as_slice() else { return None };
            Some(tab.entity_id())
        })?.context("Expected one Files tab")
    }

    fn assert_files_title(&self, cx: &mut AsyncApp, title: &str) -> Result<()> {
        let id = self.only_files_tab(cx)?;
        self.assert_visible(cx, &format!("tab-title-files-{id}"), true)?;
        self.assert_visible(cx, &format!("files-sidebar-close-{id}"), true)?;
        self.assert_visible(cx, "sidebar-folder-menu", false)?;
        ensure!(self.update(cx, |v, _, cx| v.files_panes.tabs.first()
            .is_some_and(|tab| tab.read(cx).sidebar_title() == title))?, "Expected Files title {title}");
        Ok(())
    }

    async fn verify_live_ui(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "startup", |v| v.tabs_available()).await?;
        self.click(cx, "title-add")?;
        self.click(cx, "new-thread")?;
        self.wait(cx, "sending tab", |v| {
            v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        let source = self.update(cx, |v, _, _| v.tabs[v.active_tab.unwrap()].opening.clone())?;
        if let Ok(name) = std::env::var("FUZUKUE_SHOT_MCP_PROMPT") {
            return self.inspect_prompt(cx, &name).await;
        }
        if std::env::var_os("FUZUKUE_SHOT_YUMARK_APP").is_some() {
            let trace = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
                .with_file_name("ui-actions.log");
            self.audit_desktop(cx, &source, &trace).await?;
            eprintln!("Live app receipts\n{}", std::fs::read_to_string(trace)?);
            return Ok(());
        }
        for text in ["Mention observations.pdf", "Fixture live UI"] {
            self.update(cx, |v, w, cx| {
                let input = &v.drafts[v.selected.as_ref().unwrap()].input;
                input.update(cx, |input, cx| input.set_value(text, w, cx));
                v.send(w, cx);
            })?;
            if text.starts_with("Mention") {
                self.wait(cx, "first turn", |v| {
                    v.selected.as_ref().is_some_and(|id| {
                        v.drafts[id].post.is_none()
                            && v.transcript.as_ref().is_some_and(|t| !t.active)
                    })
                })
                .await?;
            }
        }
        self.wait(cx, "MCP pin after opening four files", |v| {
            v.tabs_available()
                && v.active_tab.is_some_and(|i| {
                    v.tabs[i].pinned
                        && v.tabs[i]
                            .document
                            .as_ref()
                            .is_some_and(|d| d.locator.relative_path == sample::ENTRY)
                })
        })
        .await?;
        ensure!(
            self.update(cx, |v, _, cx| {
                let Some(Ok(viewer)) = v.active_document() else {
                    return false;
                };
                viewer
                    .read(cx)
                    .shot_source_input()
                    .is_some_and(|input| input.read(cx).selected_value().as_ref() == sample::SELECTION)
                    && [sample::ENTRY, "figure.png", "observations.pdf", "model.rs"]
                        .iter()
                        .all(|path| {
                            v.tabs
                                .iter()
                                .filter(|t| {
                                    t.document
                                        .as_ref()
                                        .is_some_and(|d| d.locator.relative_path == *path)
                                })
                                .count()
                                == 1
                        })
            })?,
            "MCP selection or file identity changed"
        );
        self.wait_editor(cx, "MCP Yumark render or diagnostic", |viewer, _| {
            viewer.shot_yumark().is_some() || viewer.shot_yumark_error().is_some()
        })
        .await?;
        if std::env::var_os("FUZUKUE_YUMARK_CANVAS").is_some() {
            self.wait_editor(cx, "Yumark page", |viewer, _| {
                viewer.shot_yumark().is_some()
            })
            .await?;
            let trace = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
                .with_file_name("ui-actions.log");
            std::fs::write(trace.with_file_name("yumark-ready"),"ready")?;
            self.wait(cx, "Yumark commands", |_| {
                std::fs::read_to_string(&trace)
                    .unwrap_or_default()
                    .matches("yumark_zoom ok")
                    .count()
                    == 2
            })
            .await?;
        }
        self.capture(cx, "mcp-open-file.png")?;
        let trace = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
            .with_file_name("ui-actions.log");
        self.update(cx, |v, w, cx| {
            let index = v.tabs.iter().position(|t| t.opening == source).unwrap();
            v.activate_tab(index, w, cx);
        })?;
        if std::env::var_os("FUZUKUE_SHOT_MCP_AUDIT").is_some() {
            self.audit_desktop(cx, &source, &trace).await?;
            eprintln!("Live fixture receipts\n{}", std::fs::read_to_string(&trace)?);
            return Ok(());
        }
        for group in 0..3 {
            self.wait(cx, "guard source", |v| {
                v.tabs_available()
                    && v.activating.is_none()
                    && v.selected_opening.as_ref() == Some(&source)
                    && v.selected.as_ref().is_some_and(|id| v.drafts[id].post.is_none())
                    && v.transcript.as_ref().is_some_and(|t| !t.active)
            })
            .await?;
            self.update(cx, |v, w, cx| {
                let input = &v.drafts[v.selected.as_ref().unwrap()].input;
                input.update(cx, |input, cx| {
                    input.set_value(format!("Fixture modal {group}"), w, cx)
                });
                v.send(w, cx);
            })?;
            let marker = trace.with_file_name(format!("guard-{group}"));
            let start = std::time::Instant::now();
            while !marker.exists() {
                ensure!(
                    start.elapsed() < std::time::Duration::from_secs(30),
                    "Modal rejection group {group} did not finish"
                );
                smol::Timer::after(std::time::Duration::from_millis(50)).await;
            }
            self.update(cx, |v, w, cx| {
                assert!(w.has_active_dialog(cx));
                w.close_dialog(cx);
                let index = v.tabs.iter().position(|t| t.opening == source).unwrap();
                v.activate_tab(index, w, cx);
            })?;
        }
        for (text, marker, image) in [
            ("Fixture extended UI", "chat_draft ok", "mcp-draft.png"),
            ("Fixture plan UI", "plan_field rejected", "mcp-plan.png"),
        ] {
            self.wait(cx, "source available", |v| {
                v.tabs_available()
                    && v.selected_opening.as_ref() == Some(&source)
                    && v.transcript.as_ref().is_some_and(|t| !t.active)
            })
            .await?;
            self.update(cx, |v, w, cx| {
                let input = &v.drafts[v.selected.as_ref().unwrap()].input;
                input.update(cx, |input, cx| input.set_value(text, w, cx));
                v.send(w, cx);
            })?;
            let start = std::time::Instant::now();
            loop {
                let log = std::fs::read_to_string(&trace)?;
                if log.contains("tex_output_pdf ok") && !trace.with_file_name("tex-ready").exists()
                {
                    self.wait_editor(cx, "MCP split TeX output", |viewer, cx| {
                        viewer.shot_reference_is("paper.pdf", cx)
                    })
                    .await?;
                    self.wait_for_pdf(cx).await?;
                    self.capture(cx, "mcp-tex-output.png")?;
                    std::fs::write(trace.with_file_name("tex-ready"), "ready")?;
                }
                let done = if text == "Fixture extended UI" {
                    log.matches(marker).count() == 2
                } else {
                    log.contains(marker)
                };
                if done {
                    break;
                }
                ensure!(
                    start.elapsed() < std::time::Duration::from_secs(45),
                    "Incomplete {text}\n{log}"
                );
                smol::Timer::after(std::time::Duration::from_millis(60)).await;
            }
            if text == "Fixture extended UI" {
                self.wait(cx, "extended turn", |v| {
                    v.transcript.as_ref().is_some_and(|t| !t.active)
                })
                .await?;
                ensure!(
                    self.update(cx, |v, _, cx| v.drafts[v.selected.as_ref().unwrap()]
                        .input
                        .read(cx)
                        .value()
                        == "Local draft intact")?
                );
            } else {
                ensure!(self.update(cx, |v, _, cx| v
                    .research
                    .plan_input(0)
                    .is_some_and(|i| i.read(cx).value() == "Describe the observations"))?);
            }
            self.capture(cx, image)?;
        }
        eprintln!(
            "Live fixture receipts\n{}",
            std::fs::read_to_string(&trace)?
        );
        Ok(())
    }

    async fn verify_desk_paper(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "dismiss-file-notice")?;
        self.click(cx, "title-add")?;
        self.click(cx, "new-thread")?;
        self.wait(cx, "new paper discussion", |v| v.transcript.is_some() && v.tabs_available()).await?;
        let send = |cx: &mut AsyncApp, text| {
            self.update(cx, |v, window, cx| {
                let input = &v.drafts[v.selected.as_ref().unwrap()].input;
                input.update(cx, |input, cx| input.set_value(text, window, cx));
                v.send(window, cx);
            })
        };
        let (count, chat) = self.update(cx, |v, _, _| (v.tabs.len(), v.active_tab.unwrap()))?;
        send(cx, "Mention observations.pdf")?;
        self.wait(cx, "plain mention finished", |v| v.selected.as_ref().is_some_and(|id|
            v.drafts[id].post.is_none() && v.transcript.as_ref().is_some_and(|t| !t.active))).await?;
        ensure!(self.update(cx, |v, _, _| v.tabs.len() == count)?);
        send(cx, "Fixture discuss observations")?;
        let (address, source, request_id) = self.update(cx, |v, _, _| {
            let post = v.drafts[v.selected.as_ref().unwrap()].post.as_ref().unwrap();
            (v.address, v.tabs[chat].opening.clone(), post.id.clone())
        })?;
        self.wait(cx, "desk requested a PDF tab", |v| v.tabs_available() && v.tabs.len() == count + 1
            && v.active_tab.and_then(|i| v.tabs[i].document.as_ref())
                .is_some_and(|doc| doc.locator.relative_path == "observations.pdf")).await?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        self.capture(cx, "dev-workspace-paper.png")?;
        // Another connection retrying the same post gets only its original receipt.
        let replay = Request::PostFromEditorTab {
            source: source.clone(), client_request_id: request_id,
            text: "Fixture discuss observations".into(), attachment_ids: Vec::new(),
        };
        let mut retry = crate::wire::Connection::open(address, &replay).await?;
        ensure!(matches!(retry.bounded_receive().await?, Response::Accepted { .. }));
        let closed = retry.bounded_receive().await.expect_err("Paper request replayed");
        ensure!(closed.downcast_ref::<std::io::Error>().is_some_and(|error|
            error.kind() == std::io::ErrorKind::UnexpectedEof));
        let mut stale = source;
        stale.generation += 1;
        let denied = crate::wire::command(address, &Request::PostFromEditorTab {
            source: stale, client_request_id: "stale-tab".into(),
            text: "Fixture discuss observations".into(), attachment_ids: Vec::new(),
        }).await?;
        ensure!(matches!(denied, Response::Error { code, .. } if code == "tab_closed"));
        self.click(cx, "title-add")?;
        self.hover(cx, "new-workspace-file")?;
        self.wait_visible(cx, "recent-file-3").await?;
        self.capture(cx, "dev-workspace-history.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.assert_visible(cx, "title-add-menu", false)?;

        self.select_sidebar_tab(cx, chat).await.context("Return from paper to chat")?;
        self.wait(cx, "paper discussion idle", |v| v.transcript.as_ref().is_some_and(|t| !t.active)).await?;
        send(cx, "Fixture discuss observations")?;
        self.update(cx, |v, window, cx| {
            v.drafts[v.selected.as_ref().unwrap()].input.update(cx, |input, cx| {
                input.set_value("Unsent draft", window, cx);
            });
        })?;
        self.wait(cx, "second paper discussion", |v| v.tabs_available() && v.pending_papers.is_empty()
            && v.selected.as_ref().is_some_and(|id| v.drafts[id].post.is_none())
            && v.transcript.as_ref().is_some_and(|t| !t.active)).await?;
        ensure!(self.update(cx, |v, _, cx| v.active_tab == Some(chat) && v.tabs.len() == count + 1
            && v.drafts[v.selected.as_ref().unwrap()].input.read(cx).value() == "Unsent draft")?,
            "Repeated paper request duplicated a tab or interrupted the draft");
        let Response::Documents { documents } = crate::wire::command(address, &Request::ListRecentDocuments).await?
        else { anyhow::bail!("Recent documents unavailable") };
        ensure!(documents.first().is_some_and(|doc| doc.locator.relative_path == "observations.pdf"));
        ensure!(documents.iter().filter(|doc| doc.locator.relative_path == "observations.pdf").count() == 1);
        self.close_sidebar_tab(cx, count).await.context("Close the paper after the repeated request")?;
        self.wait(cx, "closed paper", |v| v.tabs_available() && v.tabs.len() == count).await?;
        let paper = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?).join("observations.pdf");
        std::fs::rename(&paper, paper.with_extension("removed"))?;
        self.click(cx, "title-add")?;
        self.hover(cx, "new-workspace-file")?;
        self.wait_visible(cx, "recent-file-3").await?;
        self.click(cx, "recent-file-3")?;
        self.wait_visible(cx, "recent-unavailable-3").await?;
        self.capture(cx, "dev-workspace-missing.png")?;
        ensure!(self.update(cx, |v, _, _| v.tabs.len() == count)?);
        self.key(cx, "escape")?;
        self.select_sidebar_tab(cx, chat).await.context("Return from paper to chat")?;
        self.tap(cx, "title-add")?;
        self.tap(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        let id = self.only_files_tab(cx)?;
        self.assert_visible(cx, &format!("files-sidebar-tab-{id}"), true)?;
        self.tap(cx, "title-add")?;
        self.tap(cx, "open-files-main")?;
        let second = self.update(cx, |v, _, _| v.files_panes.active)?.context("Missing second Files tab")?;
        ensure!(id != second && self.update(cx, |v, _, _| v.files_panes.tabs.len() == 2)?);
        self.click(cx, "files-main-close")?;
        ensure!(self.only_files_tab(cx)? == id);
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, &format!("tab-{chat}"))?;
        self.wait(cx, "chat restored with Files in background", |v| {
            v.files_panes.active.is_none() && v.transcript.is_some()
        }).await?;
        self.click(cx, &format!("files-sidebar-close-{id}"))?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.tabs.is_empty())?);
        ensure!(self.update(cx, |v, _, cx| v.active_tab == Some(chat) && v.tabs.len() == count
            && v.drafts[v.selected.as_ref().unwrap()].input.read(cx).value() == "Unsent draft")?);
        self.capture(cx, "dev-sidebar-closed.png")?;
        self.verify_folder_tabs(cx, chat).await
    }

    fn middle_click_folder(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds(id).context("Missing folder")?.center();
            let button = MouseButton::Middle;
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                position, button, click_count: 1, ..Default::default()
            }), cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                position, button, click_count: 1, ..Default::default()
            }), cx);
            Ok(())
        })?
    }

    async fn verify_folder_tabs(&self, cx: &mut AsyncApp, chat: usize) -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        std::fs::create_dir_all(root.join("Survey/Drafts"))?;
        std::fs::write(root.join("Survey/Drafts/report.md"), "# Survey")?;
        std::fs::create_dir(root.join("Notes/Archive/Drafts/Reviewed"))?;

        self.resize_scenario(cx, 1280., 900.).await?;
        self.click(cx, "title-add")?;
        self.tap(cx, "browse-workspace")?;
        self.wait_visible(cx, "folder-root-0").await?;
        self.tap(cx, "folder-root-0")?;
        self.wait_visible(cx, "new-tab-folder-row-1-Notes").await?;
        self.tap(cx, "new-tab-folder-row-1-Notes")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        let notes = self.only_files_tab(cx)?;
        for name in ["Archive", "Drafts", "Reviewed"] {
            let row = format!("files-main-row-{name}");
            self.wait_visible(cx, &row).await?;
            self.click(cx, &row)?;
        }
        self.click(cx, "files-main-back")?;
        self.wait_visible(cx, "files-main-row-note0.md").await?;
        self.click(cx, "files-main-sort-Name")?;
        self.click(cx, "files-main-row-note0.md")?;
        self.key(cx, "end")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.assert_files_title(cx, "Drafts")?;
        let state = self.update(cx, |v, _, cx| v.files_panes.main().unwrap().read(cx).shot_state())?;
        self.wait_visible(cx, "files-main-row-note63.md").await
            .with_context(|| format!("Last row after opening preview, state {state:?}"))?;
        self.assert_visible(cx, "files-main-row-note0.md", false)?;
        ensure!(state.0 == filer_core::SortState::Asc(filer_core::Column::Name)
            && state.1.as_deref() == Some("Notes/Archive/Drafts/note63.md") && state.2 < px(0.));

        self.resize_scenario(cx, 420., 720.).await?;
        self.tap(cx, "title-add")?;
        self.tap(cx, "browse-workspace")?;
        self.wait_visible(cx, "folder-root-0").await?;
        self.tap(cx, "folder-root-0")?;
        self.wait_visible(cx, "new-tab-folder-row-1-Survey").await?;
        self.tap(cx, "new-tab-folder-row-1-Survey")?;
        let survey = self.update(cx, |v, _, _| v.files_panes.active)?.context("Missing Survey")?;
        self.wait_visible(cx, "files-main-menu-row-Drafts").await?;
        self.tap(cx, "files-main-menu-row-Drafts")?;
        self.wait_visible(cx, "files-main-open-new-tab").await?;
        self.capture(cx, "folder-tabs-narrow.png")?;
        self.tap(cx, "files-main-open-new-tab")?;
        self.wait_visible(cx, "files-main-row-report.md").await?;
        let drafts = self.update(cx, |v, _, _| v.files_panes.active)?.context("Missing Survey/Drafts")?;
        ensure!(self.update(cx, |v, _, cx| {
            let labels = v.files_panes.labels(cx);
            labels.len() == 3 && labels[0].title == "Drafts" && labels[2].title == "Drafts"
                && labels[0].detail == "Archive" && labels[2].detail == "Survey"
                && v.files_panes.main().unwrap().read(cx).shot_state().0 == filer_core::SortState::None
        })?, "Same-name folders should have independent labels and sorting");

        let row = |cx: &mut AsyncApp| {
            self.update(cx, |_, w, _| w.shot_element_bounds("files-main-row-report.md"))?
                .context("Missing narrow Files row")
        };
        let before = row(cx)?;
        self.key(cx, "ctrl-b")?;
        self.wait_visible(cx, &format!("files-sidebar-close-{survey}")).await?;
        self.assert_visible(cx, "sidebar-backdrop", true)?;
        ensure!(row(cx)? == before, "Opening the sidebar resized the narrow Files pane");
        self.capture(cx, "folder-tabs-sidebar-narrow.png")?;
        self.resize_scenario(cx, 1280., 900.).await?;
        self.wait_visible(cx, &format!("files-sidebar-close-{survey}")).await?;
        self.click(cx, &format!("files-sidebar-close-{survey}"))?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.active == Some(drafts))?);
        self.click(cx, &format!("tab-{chat}"))?;
        self.wait(cx, "draft between folders", |v| v.transcript.is_some()).await?;
        self.click(cx, &format!("files-sidebar-tab-{notes}"))?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.wait_visible(cx, "files-main-sort-Modified").await?;
        self.assert_visible(cx, "files-main-row-note63.md", true)?;
        ensure!(self.update(cx, |v, _, cx| v.files_panes.main().unwrap().read(cx).shot_state() == state)?,
            "Selection, scroll or sort changed on return");
        self.capture(cx, "folder-tabs.png")?;
        self.click(cx, "files-main-forward")?;
        self.assert_visible(cx, "files-main-preview-text", false)?;
        self.click(cx, "files-main-back")?;
        self.wait_visible(cx, "files-main-row-Reviewed").await?;
        self.middle_click_folder(cx, "files-main-row-Reviewed")?;
        let reviewed = self.update(cx, |v, _, _| v.files_panes.active)?.context("Missing Reviewed")?;
        ensure!(reviewed != notes && self.update(cx, |v, _, _| v.files_panes.tabs.len() == 3)?);
        self.click(cx, &format!("files-sidebar-close-{reviewed}"))?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.active == Some(drafts))?);
        self.click(cx, "files-main-close")?;
        self.wait_visible(cx, "files-main-row-Reviewed").await?;
        self.middle_click_folder(cx, "files-main-row-Reviewed")?;
        let reopened = self.update(cx, |v, _, _| v.files_panes.active)?.context("Missing reopened tab")?;
        ensure!(reopened != reviewed && reopened != notes);
        self.update(cx, |v, window, cx| v.close_files(reviewed, window, cx))?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.active == Some(reopened))?);
        self.click(cx, "files-main-close")?;
        self.click(cx, "files-main-close")?;
        self.wait(cx, "last folder closed", |v| v.files_panes.tabs.is_empty() && v.transcript.is_some()).await?;
        ensure!(self.update(cx, |v, _, cx| v.active_tab == Some(chat)
            && v.drafts[v.selected.as_ref().unwrap()].input.read(cx).value() == "Unsent draft")?);
        Ok(())
    }

    async fn verify_workspace_menu(&self, cx: &mut AsyncApp) -> Result<()> {
        let previous = self.update(cx, |_, window, _| window.viewport_size())?;
        self.resize_scenario(cx, 1320., 800.).await?;
        self.click(cx, "title-add")?;
        self.wait_visible(cx, "browse-workspace").await?;
        self.hover(cx, "new-workspace-file")?;
        self.wait_visible(cx, "recent-file-3").await?;
        self.hover(cx, "folder-root-0")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.hover(cx, "folder-row-1-Notes")?;
        self.wait_visible(cx, "folder-row-2-Notes/existing.md").await?;
        self.assert_visible(cx, "folder-here-2", true)?;
        self.assert_visible(cx, "title-add-menu", true)?;
        self.capture(cx, "dev-workspace-hover.png")?;
        self.click(cx, "folder-row-2-Notes/existing.md")?;
        self.assert_visible(cx, "title-add-menu", false)?;
        self.wait(cx, "workspace file reused", |client| client.tabs_available()
            && client.tabs.iter().filter(|tab| tab.document.as_ref()
                .is_some_and(|doc| doc.locator.relative_path == "Notes/existing.md")).count() == 1).await?;
        self.resize_scenario(cx, 420., 720.).await?;
        self.tap(cx, "title-add")?;
        self.capture(cx, "dev-workspace-add.png")?;
        self.wait_visible(cx, "browse-workspace").await?;
        self.tap(cx, "browse-workspace")?;
        self.wait_visible(cx, "recent-file-4").await?;
        self.capture(cx, "dev-workspace-recent.png")?;
        self.tap(cx, "folder-root-0")?;
        self.wait_visible(cx, "folder-row-1-Notes").await?;
        self.tap(cx, "folder-row-1-Notes")?;
        self.wait_visible(cx, "folder-row-2-Notes/Archive").await?;
        self.capture(cx, "dev-workspace-touch.png")?;
        self.tap(cx, "folder-back-2")?;
        self.tap(cx, "folder-back-1")?;
        self.tap(cx, "recent-file-4")?;
        self.wait(cx, "recent TeX tab", |client| client.tabs_available() && client.active_tab
            .and_then(|index| client.tabs[index].document.as_ref())
            .is_some_and(|doc| doc.locator.relative_path == "Notes/Archive/Drafts/main.tex")).await?;
        self.update(cx, |_, window, _| window.resize(previous))?;
        let id = self.only_files_tab(cx)?;
        self.wait_visible(cx, &format!("files-sidebar-tab-{id}")).await?;
        self.assert_files_title(cx, "Notes")?;
        Ok(())
    }

    async fn verify_open_file(&self, cx: &mut AsyncApp) -> Result<()> {
        // Fit the registered roots and three directory listings side by side.
        let previous = self.update(cx, |_, window, _| {
            let previous = window.viewport_size();
            window.resize(gpui_kit::size(px(1320.), px(800.)));
            previous
        })?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-file")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.capture(cx, "dev-file-roots.png")?;
        // The saved Notes folder sorts after the fixture-toryo project.
        self.hover(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.assert_visible(cx, "folder-here-1", false)?;
        self.hover(cx, "folder-row-1-Notes/Archive")?;
        let drafts = "folder-row-2-Notes/Archive/Drafts";
        self.wait_visible(cx, drafts).await?;
        for hidden in [".lake", "target", "node_modules", "output"] {
            self.assert_visible(cx, &format!("folder-row-2-Notes/Archive/{hidden}"), false)?;
        }
        cx.update_window(self.handle, |_, window, _| {
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            ensure!(bounds("folder-picker-0")?.right() == bounds("folder-picker-1")?.left());
            ensure!(bounds("folder-picker-1")?.right() == bounds("folder-picker-2")?.left());
            ensure!(bounds("folder-picker-2")?.top() == bounds("folder-row-1-Notes/Archive")?.top());
            let existing = bounds("folder-row-2-Notes/Archive/existing.md")?;
            ensure!(bounds(drafts)?.bottom() == existing.top());
            ensure!(existing.bottom() == bounds("folder-row-2-Notes/Archive/summary.md")?.top());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dev-file-open.png")?;
        self.hover(cx, drafts)?;
        let file = "folder-row-3-Notes/Archive/Drafts/main.tex";
        self.wait_document_button(cx, file).await.context("Hover into Drafts")?;
        self.assert_visible(cx, "folder-picker-3-more", true)?;
        self.capture(cx, "dev-file-deep.png")?;
        self.click(cx, file)?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.wait(cx, "nested TeX tab", |client| !client.tab_busy && client.active_tab
            .and_then(|index| client.tabs.get(index))
            .is_some_and(|tab| tab.viewer.is_some() && tab.document.as_ref()
                .is_some_and(|doc| doc.locator.relative_path == "Notes/Archive/Drafts/main.tex"))).await?;
        self.wait_visible(cx, "document-tex-preview").await?;
        self.capture(cx, "dev-file-opened.png")?;
        self.update(cx, |_, window, _| window.resize(previous))?;

        self.search(cx, "").await?;
        let focus = self.update(cx, |_, window, cx| window.focused(cx))?.context("Missing search focus")?;
        self.key(cx, "ctrl-o")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.key(cx, "up")?;
        self.key(cx, "right")?;
        self.wait_visible(cx, "folder-row-1-Notes/Archive").await?;
        self.key(cx, "right")?;
        self.wait_visible(cx, drafts).await?;
        self.key(cx, "right")?;
        self.wait_document_button(cx, file).await.context("Keyboard navigation into Drafts")?;
        let last = "folder-row-3-Notes/Archive/Drafts/note63.md";
        self.assert_visible(cx, last, false)?;
        self.key(cx, "up")?;
        self.wait_visible(cx, last).await?;
        self.assert_visible(cx, file, false)?;
        self.assert_visible(cx, "folder-picker-3-up", true)?;
        self.key(cx, "right")?;
        self.assert_visible(cx, "folder-picker-3", true)?;
        self.assert_visible(cx, "folder-picker-4", false)?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        ensure!(self.update(cx, |_, window, _| focus.is_focused(window))?, "Escape lost search focus");
        self.click(cx, "open-document")?;
        self.wait_visible(cx, "folder-root-1").await?;
        self.tap(cx, "folder-root-1")?;
        self.wait_visible(cx, "folder-row-1-Notes/existing.md").await?;
        self.key(cx, "up")?;
        self.key(cx, "enter")?;
        self.wait(cx, "saved folder file opened from search", |client| !client.sidebar_search.visible
            && client.active_tab.and_then(|index| client.tabs.get(index)).and_then(|tab| tab.document.as_ref())
                .is_some_and(|doc| doc.locator.relative_path == "Notes/existing.md")).await?;
        Ok(())
    }

    pub(super) async fn verify_files(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "client startup", |view| {
            !view.fetching && !view.tab_busy
        })
        .await?;
        // Leave room for the listing and preview in both panes, including
        // the column headers after changing the fonts below.
        self.resize_scenario(cx, 1280., 900.).await?;
        if let Ok(stage) = std::env::var("FUZUKUE_SHOT_SUPPLEMENTS") {
            return self.verify_supplements(cx, stage == "restart").await;
        }
        self.capture_font_settings(cx)?;
        let folder =
            std::env::var("FUZUKUE_SHOT_FILES_DIR").context("Missing Files fixture directory")?;
        let main_folder = format!("files-main-row-{folder}");
        let right_folder = format!("files-right-row-{folder}");
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-files-right")?;
        self.wait_visible(cx, "files-right-root-0").await?;
        ensure!(self.update(cx, |v, _, _| v.files_panes.tabs.is_empty())?);
        self.click(cx, "files-right-close")?;
        self.click(cx, "title-add")?;
        self.click(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let root = window
                .shot_element_bounds("files-main-root-0")
                .context("Missing Files root")?;
            let grip = window
                .shot_element_bounds("sidebar-divider")
                .context("Missing sidebar grip")?;
            let edge = point(root.left() + px(2.), root.center().y);
            ensure!(edge.x > grip.center().x && edge.x < grip.right());
            click_at(window, cx, edge);
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait_visible(cx, &main_folder).await?;
        self.click(cx, &main_folder)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-row-field-notes10.txt")
            .await?;
        self.assert_files_title(cx, &folder)?;
        let id = self.only_files_tab(cx)?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id: &str| {
                window
                    .shot_element_bounds(id)
                    .with_context(|| format!("Missing {id}"))
            };
            let first = bounds("files-main-row-Archive")?;
            let second = bounds("files-main-row-field-notes2.txt")?;
            let third = bounds("files-main-row-field-notes10.txt")?;
            let row = bounds(&format!("files-sidebar-row-{id}"))?;
            let close = bounds(&format!("files-sidebar-close-{id}"))?;
            ensure!(row.right() == bounds("sidebar-divider-line")?.right());
            ensure!(close.right() == bounds("sidebar-divider")?.left());
            ensure!(
                first.top() < second.top() && second.top() < third.top(),
                "Expected folders first and natural name order"
            );
            for target in [
                first,
                second,
                third,
                bounds("files-main-refresh")?,
                bounds("files-main-columns")?,
                bounds("files-main-path")?,
                bounds(&format!("files-sidebar-tab-{id}"))?,
                close,
            ] {
                ensure!(
                    target.size.height >= TOUCH_TARGET && target.size.width >= TOUCH_TARGET,
                    "Expected a 44 px touch target"
                );
            }
            Ok::<_, anyhow::Error>(())
        })??;

        // Starting at the first file, Up selects the folder. Down must
        // return to the file before Enter opens its text preview.
        self.click(cx, "files-main-row-field-notes2.txt")?;
        self.key(cx, "up")?;
        self.key(cx, "down")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.click(cx, "files-main-refresh")?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.assert_files_title(cx, &folder)?;
        self.capture(cx, "files-main.png")?;

        self.click(cx, "files-main-preview-other")?;
        self.wait_visible(cx, "files-right-preview-text")
            .await
            .context("Opening the main preview in the right Files pane")?;
        self.wait_visible(cx, "files-right-root-0").await?;
        self.click(cx, "files-right-root-0")?;
        self.wait_visible(cx, &right_folder).await?;
        self.tap(cx, &right_folder)?;
        // Open a different file so the two panes must keep separate previews.
        let right_file = "files-right-row-field-notes10.txt";
        self.wait_visible(cx, right_file).await?;
        self.capture(cx, "files-right-listing.png")?;
        // GPUI delivers a synthetic tap as a mouse click on X11. Open the
        // selection explicitly instead of relying on a double tap across lists.
        self.tap(cx, right_file)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-right-preview-text")
            .await
            .context("Opening a file from the right Files pane listing")?;
        self.assert_visible(cx, "files-main-preview-text", true)?;
        self.capture(cx, "files-right.png")?;

        self.tap(cx, "files-right-columns")?;
        self.wait_visible(cx, "files-right-font").await?;
        self.tap(cx, "files-right-font")?;
        self.tap(cx, "font-pane-size")?;
        self.tap(cx, "font-pane-size-option-1")?;
        self.update(cx, |_, window, cx| window.close_dialog(cx))?;
        self.tap(cx, "files-main-columns")?;
        self.wait_visible(cx, "files-main-font").await?;
        self.tap(cx, "files-main-font")?;
        self.tap(cx, "font-pane-family")?;
        self.tap(cx, "font-pane-family-option-1")?;
        self.tap(cx, "font-pane-size")?;
        self.tap(cx, "font-pane-size-option-5")?;
        ensure!(
            self.update(cx, |view, _, cx| {
                let panes = &view.files_panes;
                panes.main().and_then(|pane| pane.read(cx).font().size()) == Some(px(20.))
                    && panes.right().and_then(|pane| pane.read(cx).font().size()) == Some(px(12.))
                    && cx.theme().font_size == px(14.)
                    && fonts::editing(cx).size() == Some(px(18.))
            })?,
            "File pane fonts must be independent of each other and the global fonts"
        );
        self.update(cx, |_, window, cx| window.close_dialog(cx))?;
        self.wait_visible(cx, "files-main-preview-text").await?;
        self.wait_visible(cx, "files-right-preview-text").await?;
        self.capture(cx, "files-font-override.png")?;
        self.click(cx, "files-right-close")?;
        self.click(cx, "files-main-preview-close")?;
        self.verify_files_reading(cx).await
    }

    async fn verify_files_reading(&self, cx: &mut AsyncApp) -> Result<()> {
        use crate::reading::{Anchor, Color, Notebook};
        use super::sidebar_resize::mouse_drag;

        self.resize_scenario(cx, 1440., 900.).await?;
        let open = |cx: &mut AsyncApp| -> Result<()> {
            self.click(cx, "files-main-row-main.pdf")?;
            self.key(cx, "enter")
        };
        self.wait_visible(cx, "files-main-row-main.pdf").await?;
        open(cx)?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        self.wait_visible(cx, "reading-term-0").await?;
        self.click(cx, "reading-term-0")?;
        self.wait_visible(cx, "reading-definition").await?;
        self.capture(cx, "files-reading-glossary.png")?;

        self.click(cx, "reading-section-2")?;
        self.wait_visible(cx, "reading-paragraph-2").await?;
        self.wait_visible(cx, "pdf-page-image-1").await?;
        self.capture(cx, "files-reading-section.png")?;
        self.click(cx, "pdf-prev")?;
        self.wait_visible(cx, "reading-paragraph-0").await?;
        self.click(cx, "pdf-next")?;
        self.wait_visible(cx, "reading-paragraph-1").await?;
        self.click(cx, "reading-prev")?;
        self.wait_visible(cx, "pdf-page-image-0").await?;

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let page = window.shot_element_bounds("pdf-page-image-0").context("first page")?;
            // The opening line of the synthetic letter-size note.
            let at = |x| point(page.left() + page.size.width * (x / 612.0),
                page.top() + page.size.width * (99.0 / 612.0));
            mouse_drag(window, cx, at(94_f32), at(210_f32), |_, _| Ok(()))
        })??;
        self.wait_visible(cx, "reading-color-2").await?;
        self.click(cx, "reading-color-2")?;
        self.wait_visible(cx, "reading-remove").await?;
        self.wait_visible(cx, "reading-mark-note").await?;
        self.click(cx, "reading-mark-note")?;
        self.click(cx, "reading-editor")?;
        let note = include_str!("../../../../../tests/fixtures/reading-companion/synthetic/note/local-note.txt").trim();
        self.paste_editor(cx, note)?;
        self.click(cx, "reading-save")?;
        self.assert_visible(cx, "reading-editor", false)?;
        self.click(cx, "files-main-preview-close")?;
        self.wait_visible(cx, "files-main-row-main.pdf").await?;
        let path = std::fs::read_dir(crate::client_state_dir().join("reading"))?
            .filter_map(Result::ok).map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .context("local reading notebook")?;
        let book: Notebook = serde_json::from_slice(&std::fs::read(path)?)?;
        let mark = book.entries.first().context("saved highlight")?;
        ensure!(matches!(&mark.anchor, Anchor::Quote { page: 1, quote, .. } if quote.contains("input")));
        ensure!(mark.note == note && mark.color == Color::Blue);
        open(cx)?;
        let restored = format!("pdf-hl-0-{}-0", mark.id);
        self.wait_visible(cx, &restored).await?;
        self.wait_visible(cx, "reading-selected").await.context("restored local annotation")?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        self.click(cx, &restored)?;
        self.wait_visible(cx, "reading-selected").await?;
        self.capture(cx, "files-reading-restored.png")?;
        self.click(cx, "files-main-slides")?;
        self.wait_visible(cx, "slides-quote").await?;
        self.capture(cx, "files-slides-select.png")?;
        self.click(cx, "slides-quote")?;
        self.wait_visible(cx, "slides-change").await?;
        self.click(cx, "slides-box")?;
        self.click(cx, "slides-right")?;
        self.click(cx, "slides-fill")?;
        self.click(cx, "slides-undo")?;
        use crate::reading::slides::{Content, Deck, Origin};
        let saved = Deck::load(&crate::client_state_dir(), &book.source)?;
        ensure!(saved.slides.len() == 1);
        let first = &saved.slides[0];
        ensure!(matches!(&first.origin, Origin::Selection {
            anchor, annotation_id: Some(id)
        } if anchor == &mark.anchor && *id == mark.id));
        ensure!(matches!(first.items[2].content, Content::Box { filled: false }));
        ensure!(first.items[2].rect.x == 84);
        ensure!(!serde_json::to_string(&saved)?.contains(note));
        self.capture(cx, "files-slides-edit.png")?;
        self.click(cx, "slides-text")?;
        self.click(cx, "slides-input")?;
        self.paste_editor(cx, "Example overlay")?;
        self.click(cx, "slides-apply")?;
        let edited = Deck::load(&crate::client_state_dir(), &book.source)?;
        ensure!(edited.slides[0].items.last().and_then(|e| e.text()) == Some("Example overlay"));
        self.click(cx, "slides-undo")?;
        self.click(cx, "slides-add")?;
        self.click(cx, "slides-page")?;
        self.wait_visible(cx, "slides-export").await?;
        self.click(cx, "slides-export")?;
        self.wait_visible(cx, "slides-excluded").await?;
        self.capture(cx, "files-slides-review.png")?;
        self.assert_visible(cx, "slides-page-image", false)?;
        self.click(cx, "slides-included")?;
        self.wait_visible(cx, "slides-page-image").await?;
        self.capture(cx, "files-slides-background.png")?;
        self.click(cx, "slides-edit")?;
        self.click(cx, "slides-export")?;
        self.wait_visible(cx, "slides-excluded").await?;
        self.assert_visible(cx, "slides-page-image", false)?;
        self.click(cx, "files-main-preview-close")?;
        self.wait_visible(cx, "files-main-row-main.pdf").await?;
        open(cx)?;
        self.wait_visible(cx, "slides-paper").await.context("restored local deck")?;
        self.wait_visible(cx, "slides-page-image").await.context("restored second slide")?;
        self.click(cx, "slides-back")?;
        self.wait_visible(cx, "reading-selected").await?;

        self.click(cx, "files-main-preview-close")?;
        self.wait_visible(cx, "files-main-row-text-averages.txt").await?;
        self.click(cx, "files-main-row-text-averages.txt")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "reading-source-paragraph-1").await?;
        self.click(cx, "reading-source-paragraph-1")?;
        self.wait_visible(cx, "reading-paragraph-1").await?;
        self.click(cx, "reading-paragraph-note")?;
        self.click(cx, "reading-editor")?;
        self.paste_editor(cx, "a = b = 3")?;
        self.click(cx, "reading-save")?;
        self.assert_visible(cx, "reading-editor", false)?;
        self.capture(cx, "files-reading-text.png")?;
        self.resize_scenario(cx, 900., 950.).await?;
        self.wait_visible(cx, "reading-source-paragraph-1").await?;
        self.capture(cx, "files-reading-narrow.png")?;
        self.click(cx, "files-main-slides")?;
        self.wait_visible(cx, "slides-translation").await?;
        self.click(cx, "slides-translation")?;
        self.wait_visible(cx, "slides-change").await?;
        self.capture(cx, "files-slides-narrow.png")?;
        self.click(cx, "files-main-preview-close")?;
        self.update(cx, |client, w, cx| client.open_research(true, w, cx))?;
        self.scroll_area_to(cx, "desk-home", &["desk-open-writing-0"])?;
        self.click(cx, "desk-open-writing-0")?;
        self.wait_visible(cx, "slides-paper").await.context("desk reopened private slides")?;
        self.click(cx, "slides-back")?;
        self.wait_visible(cx, "reading-paragraph-1").await.context("desk restored the companion note")
    }

    fn capture_font_settings(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "title-settings")?;
        let controls = [
            "font-ui-family",
            "font-ui-size",
            "font-editing-family",
            "font-editing-size",
        ];
        self.scroll_settings_to(cx, &controls)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            for id in controls {
                let size = window
                    .shot_element_bounds(id)
                    .with_context(|| format!("Missing {id}"))?
                    .size;
                ensure!(size.width >= px(44.) && size.height >= px(44.));
            }
            Ok::<_, anyhow::Error>(())
        })??;
        self.tap(cx, "font-ui-family")?;
        self.tap(cx, "font-ui-family-option-1")?;
        self.tap(cx, "font-ui-size")?;
        self.tap(cx, "font-ui-size-option-2")?;
        let ui_family = self.update(cx, |_, _, cx| cx.theme().font_family.clone())?;
        ensure!(
            self.update(cx, |_, _, cx| {
                cx.theme().font_size == px(14.)
                    && *fonts::editing(cx) == fonts::FontChoice::default()
            })?,
            "Changing the UI font changed the editor font"
        );
        self.scroll_settings_to(cx, &controls)?;
        self.tap(cx, "font-editing-family")?;
        self.tap(cx, "font-editing-family-option-2")?;
        self.tap(cx, "font-editing-size")?;
        self.tap(cx, "font-editing-size-option-4")?;
        ensure!(
            self.update(cx, |_, _, cx| {
                cx.theme().font_family == ui_family
                    && cx.theme().font_size == px(14.)
                    && fonts::editing(cx).size() == Some(px(18.))
            })?,
            "Changing the editor font changed the UI font"
        );
        self.capture(cx, "global-font-settings.png")?;
        self.update(cx, |_, window, cx| window.close_dialog(cx))
    }
}

impl Runner {
    async fn verify_supplements(&self, cx: &mut AsyncApp, restart: bool) -> Result<()> {
        use crate::reading::{supplements::Library, Source};
        self.click(cx, "title-add")?;
        self.click(cx, "open-files-main")?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        let folder = format!(
            "files-main-row-{}",
            std::env::var("FUZUKUE_SHOT_FILES_DIR")?
        );
        self.wait_visible(cx, &folder).await?;
        self.click(cx, &folder)?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "files-main-row-glasswing.pdf")
            .await?;
        self.click(cx, "files-main-row-glasswing.pdf")?;
        self.key(cx, "enter")?;
        self.wait_visible(cx, "pdf-page-image-0").await?;
        let (address, file, source) = self
            .update(cx, |v, _, cx| {
                let candidate = v.files_panes.main()?.read(cx).source_candidate(cx)?;
                Some((
                    v.address,
                    candidate.file.clone(),
                    Source {
                        locator: candidate.file.locator,
                        sha256: candidate.selection?.0,
                    },
                ))
            })?
            .context("fictional paper")?;
        let root = crate::client_state_dir();
        let mut library = Library::load(&root, &source)?;
        if !restart {
            crate::reading::supplements::offline::publisher_regression()?;
            let path = root.join("S1.pdf");
            std::fs::create_dir_all(&root)?;
            std::fs::write(
                &path,
                include_bytes!("../../../../../tests/fixtures/paper/S1.pdf"),
            )?;
            library.import(&root, &path)?;
        }
        self.click(cx, "files-main-paper")?;
        self.wait_visible(cx, "paper-detail-0").await?;
        if !restart {
            self.click(cx, "paper-add")?;
            self.click(cx, "paper-scan")?;
            self.wait_visible(cx, "paper-pick-0").await?;
            self.scroll_area_to(cx, "paper-panel", &["paper-pick-0"])?;
            self.click(cx, "paper-pick-0")?;
            self.wait_visible(cx, "paper-fetch").await?;
            self.capture(cx, "supplement-confirm.png")?;
            self.click(cx, "paper-inventory")?;
            self.click(cx, "paper-detail-0")?;
            self.scroll_area_to(cx, "paper-panel", &["paper-label"])?;
            self.click(cx, "paper-label")?;
            self.paste_editor(cx, "Fig. 2B")?;
            self.scroll_area_to(cx, "paper-panel", &["paper-connect"])?;
            self.click(cx, "paper-connect")?;
            self.wait_visible(cx, "paper-focus-0").await?;
            self.scroll_area_to(cx, "paper-panel", &["paper-focus-0"])?;
            self.click(cx, "paper-focus-0")?;
            // Leave the figure at fit width, but consult its source while zoomed in.
            for _ in 0..4 {
                self.click(cx, "pdf-zoom-in")?;
            }
            self.wait_visible(cx, "pdf-page-image-0").await?;
            self.click(cx, "paper-source-0-0")?;
            self.wait_visible(cx, "paper-viewer").await?;
            self.wait_visible(cx, "paper-loaded").await?;
            self.capture(cx, "supplement-preview.png")?;
            self.click(cx, "paper-back")?;
        } else {
            ensure!(library.attempts.len() == 1 && library.candidates.len() == 1);
            ensure!(
                library.figures.len() == 1
                    && library.figures[0].explain
                    && library.figures[0].label == "Fig. 2B"
            );
            let expected = library
                .back
                .as_ref()
                .context("saved reading position")?
                .position
                .position();
            ensure!(
                expected.zoom.is_some()
                    && library.figures[0].paper.position.position().zoom.is_none()
            );
            crate::Client::check_linked_figure(address, file, source.sha256.clone()).await?;
            self.click(cx, "pdf-fit-width")?;
            self.click(cx, "paper-resume")?;
            self.wait_visible(cx, "pdf-page-image-0").await?;
            let actual = self
                .update(cx, |client, _, cx| {
                    client
                        .files_panes
                        .main()?
                        .read(cx)
                        .shot_reading_position(cx)
                })?
                .context("restored reading position")?;
            ensure!(
                expected.page == actual.page
                    && expected.zoom == actual.zoom
                    && (expected.y - actual.y).abs() < 0.005
                    && (expected.x - actual.x).abs() < 0.005
            );
            self.click(cx, "paper-links")?;
            self.wait_visible(cx, "paper-figure-0").await?;
            self.click(cx, "paper-figure-0")?;
            self.wait_visible(cx, "pdf-page-image-0").await?;
            ensure!(self
                .update(cx, |client, _, cx| client
                    .files_panes
                    .main()?
                    .read(cx)
                    .shot_reading_position(cx))?
                .is_some_and(|p| p.zoom.is_none()));
            self.capture(cx, "supplements.png")?;
            self.resize_scenario(cx, 420., 930.).await?;
            smol::Timer::after(std::time::Duration::from_millis(400)).await;
            self.wait_visible(cx, "pdf-page-image-0").await?;
            self.wait_visible(cx, "paper-source-0-0").await?;
            self.update(cx, |_, w, _| -> Result<()> {
                let panel = w
                    .shot_element_bounds("paper-panel")
                    .context("supplement panel")?;
                let link = w
                    .shot_element_bounds("paper-source-0-0")
                    .context("figure link")?;
                let image = w
                    .shot_element_bounds("pdf-page-image-0")
                    .context("paper chart")?;
                ensure!(image.size.width > px(200.) && panel.top() > image.top() + px(120.));
                ensure!(link.bottom() <= panel.bottom() && link.right() <= panel.right());
                Ok(())
            })??;
            self.capture(cx, "supplements-narrow.png")?;
        }
        Ok(())
    }
}
