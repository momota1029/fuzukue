//! Check effects which the public, redacted ui_state cannot expose.
mod yumark_app;

use super::*;
use crate::reading::{
    supplements::{manual, Library},
    Source,
};
use fuzukue_server_protocol::{
    signed_update::LINUX_X64,
    update::{ClientIdentity, ClientUpdate},
    EditorTab, EditorTabTarget,
};
use gpui_kit::component::WindowExt as _;
use std::{fs, path::Path};

impl Runner {
    pub(super) async fn inspect_prompt(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        use fuzukue_server_protocol::{
            ui::{Action, Policy},
            PromptKind,
        };
        let spec = Action::ALL
            .iter()
            .map(|a| a.spec())
            .find(|s| s.name == name && s.policy == Policy::Confirm)
            .context("Expected an approval-gated editor action")?;
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let file = if name == "editor_save_all" {
            "paper.tex"
        } else {
            "model.rs"
        };
        let original = fs::read(root.join(file))?;
        self.update(cx, |v, w, cx| {
            let input = &v.drafts[v.selected.as_ref().unwrap()].input;
            input.update(cx, |input, cx| {
                input.set_value(format!("Fixture audit {name}"), w, cx)
            });
            v.send(w, cx);
        })?;
        self.wait(cx, name, |v| {
            v.transcript.as_ref().is_some_and(|t| {
                t.pending
                    .as_ref()
                    .is_some_and(|p| p.kind == PromptKind::Approval && p.id.starts_with("ui-"))
                    && t.lines
                        .iter()
                        .any(|l| l.text.contains(file) && l.text.contains(spec.description))
            })
        })
        .await?;
        self.capture(cx, &format!("mcp-{name}.png"))?;
        ensure!(fs::read(root.join(file))? == original);
        eprintln!("{name} prompt");
        Ok(())
    }

    pub(super) async fn audit_desktop(
        &self,
        cx: &mut AsyncApp,
        source: &EditorTab,
        trace: &Path,
    ) -> Result<()> {
        let EditorTabTarget::Conversation { thread_id } = &source.target else {
            bail!("missing source")
        };
        let dir = trace.parent().unwrap();
        fs::write(dir.join("source-id"), thread_id)?;
        let mut failures = vec![];
        let scenes: &[&str] = if std::env::var_os("FUZUKUE_SHOT_YUMARK_APP").is_some() {
            self.resize_scenario(cx, 1600., 1120.).await?;
            self.focus_editor_window(cx).await?;
            &["yumark_app", "app_file", "app_post", "app_second", "app_return"]
        } else {
            &[
                "window", "search", "archive", "editor", "sync", "connect", "conflict", "papers",
                "reading", "chat", "research", "plans",
            ]
        };
        for &scene in scenes {
            self.wait(cx, "source idle", |v| {
                v.tabs_available()
                    && v.activating.is_none()
                    && v.selected_opening.as_ref() == Some(source)
                    && v.drafts[thread_id].post.is_none()
                    && v.transcript.as_ref().is_some_and(|t| !t.active)
            })
            .await?;
            if scene.starts_with("app_") {
                self.send_app_post(cx,scene).await?;
            } else {
                self.update(cx, |v, w, cx| {
                    let input = &v.drafts[thread_id].input;
                    input.update(cx, |input, cx| {
                        input.set_value(format!("Fixture audit {scene}"), w, cx)
                    });
                    v.send(w, cx);
                })?;
            }
            let started = Instant::now();
            let signal = dir.join("inspect");
            while !dir.join(format!("done-{scene}")).exists() {
                if let Ok(reason) = fs::read_to_string(dir.join(format!("failed-{scene}"))) {
                    failures.push(format!("{scene}: {reason}"));
                    eprintln!("Scene failure {scene} {reason}");
                    break;
                }
                if signal.exists() {
                    let name = fs::read_to_string(&signal)?;
                    eprintln!("Checking {name}");
                    if let Err(e) = self.inspect_mcp(cx, &name, thread_id).await {
                        eprintln!("Inspection failed {name}: {e:#}");
                        failures.push(name.clone());
                        self.update(cx, |_, w, cx| {
                            if w.has_active_dialog(cx) {
                                w.close_dialog(cx);
                            }
                        })?;
                    }
                    fs::remove_file(&signal)?;
                }
                ensure!(
                    started.elapsed() < Duration::from_secs(75),
                    "Incomplete {scene}"
                );
                smol::Timer::after(Duration::from_millis(20)).await;
            }
            self.update(cx, |v, w, cx| {
                if w.has_active_dialog(cx) {
                    w.close_dialog(cx);
                }
                if scene == "chat" {
                    v.drafts.get_mut(thread_id).unwrap().followup_edit = None;
                }
                if scene == "research" {
                    v.research.shot_end_research(thread_id);
                }
                if scene == "plans" {
                    v.research.shot_end_plan();
                }
                let index = v.tabs.iter().position(|t| &t.opening == source).unwrap();
                v.activate_tab(index, w, cx);
            })?;
        }
        ensure!(failures.is_empty(), "Desktop checks failed {failures:?}");
        Ok(())
    }

    fn paper_source(&self, cx: &mut AsyncApp) -> Result<Source> {
        self.update(cx, |v, _, cx| {
            let candidate = v.files_panes.main()?.read(cx).source_candidate(cx)?;
            Some(Source {
                locator: candidate.file.locator,
                sha256: candidate.selection?.0,
            })
        })?
        .context("missing PDF source")
    }

    async fn inspect_mcp(&self, cx: &mut AsyncApp, name: &str, thread: &str) -> Result<()> {
        match name {
            name if name.starts_with("yumark-app-") => self.inspect_yumark_app(cx, name).await?,
            "reader" => self.wait_editor(cx, name, |v, _| v.shot_reader_position().1 > px(100.)).await?,
            "reader-page" => self.wait_visible(cx, "pdf-page-image-0").await?,
            "preview_scroll_down" => self.wait_editor(cx, name, |v, _| v.shot_reader_position().0 < px(0.)).await?,
            "preview_scroll_up" => {
                self.wait_editor(cx, name, |v, _| v.shot_reader_position().0 == px(0.)).await?;
                self.update(cx, |v, w, cx| {
                    v.tabs[v.active_tab.unwrap()].viewer.as_ref().unwrap().update(cx, |v, cx| v.shot_reader_jump(w, cx));
                })?;
                self.wait_editor(cx, name, |v, _| v.shot_reader_position().2).await?;
            }
            "preview_back" => self.wait_editor(cx, name, |v, _| !v.shot_reader_position().2).await?,
            "questions" => self.wait(cx, name, |v| v.research.ready()).await?,
            "question-created" => self.wait(cx, name, |v| v.research.question("Measure starlight?").is_some() && !v.research.writing()).await?,
            "research_note" => {
                self.wait(cx, name, |v| v.research.note_input().is_some()).await?;
            }
            "plan-fixtures" => self.update(cx, |v, _, cx| v.shot_plans(thread, cx))??,
            "fresh-plan" => {
                self.wait(cx, name, |v| v.research.active && v.tabs_available() && !v.research.writing()).await?;
                self.update(cx, |v, _, cx| {
                    v.research.shot_end_plan();
                    cx.notify();
                })?;
            }
            "plan_visit" => self.wait(cx, name, |v| v.tabs_available() && !v.research.active
                && v.active_tab.and_then(|i| v.tabs[i].document.as_ref()).is_some_and(|d| d.locator.relative_path=="atlas.pdf")).await?,
            "plan_visit_chat" => self.wait(cx, name, |v| v.tabs_available() && !v.research.active && v.selected.as_deref()==Some(thread)).await?,
            "plan_open_page" => {
                self.wait_visible(cx, "pdf-page-image-0").await?;
                ensure!(self.update(cx, |v, w, cx| v.research.sheet.as_ref().and_then(|s| s.upgrade())
                    .and_then(|s| s.read(cx).pdf()).is_some_and(|p| p.read(cx).current_page_index()==0) && w.has_active_dialog(cx))?);
                self.update(cx, |_, w, cx| w.close_dialog(cx))?;
            }
            n if n.starts_with("plan_") || n=="research_preview" => {
                let start = Instant::now();
                loop {
                    let (ok, error) = self.update(cx, |v, _, cx| (v.tabs_available() && !v.fetching && v.research.shot_plan_effect(name, cx), v.research.shot_plan_error()))?;
                    if ok { break }
                    ensure!(error.is_none() && start.elapsed()<Duration::from_secs(12), "Missing {name} effect {error:?}");
                    smol::Timer::after(Duration::from_millis(30)).await;
                }
                if matches!(name, "plan_prepare" | "plan_cite" | "research_preview") {
                    self.capture(cx, &format!("mcp-{name}.png"))?;
                }
            }
            "history-suffix" => {
                let address = self.update(cx, |v, _, _| v.address)?;
                let Response::Thread {mut thread} = wire::command(address, &Request::GetThreadWithDocumentEvents{thread_id:thread.to_owned()}).await?
                    else { bail!("Missing fixture thread") };
                let start = thread.events.iter().rposition(|e| matches!(e.body, EventBody::UserMessage {..})).context("no user post")?;
                ensure!(start > 0);
                thread.events.drain(..start);
                let page = fuzukue_server_protocol::ThreadPage {older:Some(thread.events[0].cursor), thread,
                    worker_context:vec![], unopened_documents:vec![], confirmed_post:None};
                self.update(cx, |v, w, cx| {
                    let source = v.selected_opening.clone().unwrap();
                    v.install_history_page(&source, page, w, cx);
                })?;
            }
            "chat_older" | "chat_all_history" => self.wait(cx, name, |v| v.paged_history.is_none()
                && v.transcript.as_ref().is_some_and(|t| t.lines.iter().any(|l|l.text.contains("Mention observations.pdf")))).await?,
            "chat-data" => {
                self.update(cx, |v, _, cx| {
                    let doc = v.tabs.iter().filter_map(|t| t.document.as_ref()).find(|d| d.locator.relative_path=="changes.rs")
                        .context("Missing comparison source")?;
                    let t = v.transcript.as_mut().unwrap();
                    let row = t.lines.len()-1;
                    t.document_edits.insert(row, fuzukue_server_protocol::DocumentEditReference {
                        document_id:doc.id.clone(), client_request_id:"fixture-edit".into()
                    });
                    t.lines[row].result_id = Some("fixture-result".into());
                    let cursor = t.turn_cursor().context("Missing active turn")?;
                    v.work_watch = None;
                    v.set_open_work(serde_json::json!({
                        "desk":{"cursor":cursor,"followups":[{"id":"next","text":"Measure","revision":1}]},
                        "todos":[{"id":7,"text":"Measure","spec":"Magnitude","state":"todo"}],
                        "jobs":[{"id":"job-star","text":"Check the star","state":"running","workspace":"fixture","todo_ids":[7]}]
                    }));
                    cx.notify();
                    Ok::<_, anyhow::Error>(())
                })??;
                smol::Timer::after(Duration::from_millis(200)).await;
            }
            "work_job" | "work_todo" => ensure!(self.update(cx, |v, _, _| matches!(&v.work_selection,
                Some(crate::work_pane::WorkSelection::Jobs { ids, todo_spec })
                    if ids==&["job-star"] && todo_spec.as_deref()==(name=="work_todo").then_some("Magnitude")))?),
            "work_result" => {
                self.wait(cx, name, |v| v.results.get(&(thread.to_owned(), "fixture-result".into())).is_some_and(|s| s.contains("Measured luminosity"))).await?;
                self.capture(cx, "mcp-result.png")?;
            }
            "document_compare" => self.wait(cx, name, |v| v.edit_reviews.values().any(|r|
                r.preview.as_ref().is_some_and(|p| p.text.contains("fn revised")))).await?,
            "chat_followup" => {
                ensure!(self.update(cx, |v, _, cx| v.drafts[thread].followup_edit.as_ref()
                    .is_some_and(|e| e.input.read(cx).value()=="Compare the two stars")
                    && v.followups.as_ref().unwrap()[0].text=="Measure")?);
                self.capture(cx, "mcp-followup.png")?;
            }
            "window-fixtures" => self.update(cx, |v, _, cx| {
                v.developer = Some(crate::developer::Panel::fixture("ready", "", Some("origin/main"), "cfa33c124a"));
                let current = ClientIdentity {
                    platform: LINUX_X64, sequence: 7, revision: "a".repeat(40), build_id: "a".repeat(40),
                };
                v.client_update.receive(&current, Response::UpdateAvailable { update: ClientUpdate {
                    platform: LINUX_X64, sequence: 8, revision: "b".repeat(40),
                    sha256: "c".repeat(64), location: "fuzukue-client".into(),
                } })?;
                cx.notify();
                Ok::<_, anyhow::Error>(())
            })??,
            "history-initial" | "history_refresh" | "history_more" => {
                let n = if name == "history_more" { 131 } else { 128 };
                self.wait(cx, name, |v| v.history.shot_count() == Some(n)).await?;
            }
            "pdf_outline_goto" => {
                self.wait_editor(cx, name, |v, cx| v.remote_pdf().is_some_and(|p| p.read(cx).current_page_index() == 1)).await?;
                self.capture(cx, "mcp-outline.png")?;
            }
            "search-ready" => self.wait(cx, name, |v| !v.sidebar_search.loading
                && v.sidebar_search.documents.iter().any(|d| d.locator.relative_path == "outline.pdf")).await?,
            "archive-target" => {
                let id = self.update(cx, |v, _, _| v.selected.clone())?.context("new thread")?;
                ensure!(id != thread);
                fs::write(PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?)
                    .with_file_name("archive-id"), id)?;
            }
            "chat_archive" => {
                self.wait(cx, name, |v| v.tabs_available()).await?;
            }
            "document_new_chat" | "document_reconnect" => {
                self.wait(cx, name, |v| v.tabs_available() && v.tabs.iter()
                    .filter_map(|t| t.document.as_ref()).find(|d| d.locator.relative_path == "changes.rs")
                    .and_then(|d| d.parent.as_ref()).is_some_and(|p| (p.thread_id == thread) == (name == "document_reconnect"))).await?;
            }
            "conflict" => self.update(cx, |v, _, cx| {
                v.tabs[v.active_tab.unwrap()].viewer.as_ref().unwrap().update(cx, |viewer, cx| viewer.shot_conflict(cx));
            })?,
            "editor_compare" => {
                self.wait_editor(cx, name, |v, _| v.shot_diff().is_some_and(|d| d.contains("-fn concurrent_change") && d.contains("+fn original"))).await?;
                self.capture(cx, "mcp-conflict.png")?;
            }
            "citations-ready" => self.wait_editor(cx, name, |v, _| v.shot_citations_ready()).await?,
            "reference" => {
                self.wait_editor(cx, name, |v, cx| v.shot_reference_is("cites.pdf", cx)).await?;
                self.wait_for_pdf(cx).await?;
                self.wait_editor(cx, name, |v, cx| matches!(v.shot_reference_position(cx),
                    Some((0, y, _)) if y < 0.1)).await?;
            }
            "tex_show_pdf" => {
                // At fit width a two-page PDF can still show the bottom of page
                // one when scrolled to the very end. Check movement and rendering.
                self.wait_editor(cx, name, |v, cx| matches!(v.shot_reference_position(cx),
                    Some((page, y, true)) if page == 1 || y > 0.2)).await?;
                self.capture(cx, "mcp-forward.png")?;
            }
            "tex_inverse" => {
                self.wait_editor(cx, name, |v, cx| v.shot_source_input().is_some_and(|input|
                    input.read(cx).selected_value().as_ref() == r"\bibliography{stars}")).await?;
                self.capture(cx, "mcp-inverse.png")?;
            }
            "document_reference_toggle" => self.wait_editor(cx, name, |v, cx| !v.shot_reference_is("cites.pdf", cx)).await?,
            "library" => {
                self.wait_visible(cx, "pdf-page-image-0").await?;
                let root = crate::client_state_dir();
                let mut lib = Library::load(&root, &self.paper_source(cx)?)?;
                let path = root.join("S1.pdf");
                fs::write(&path, include_bytes!("../../../../../tests/fixtures/paper/S1.pdf"))?;
                lib.import(&root, &path)?;
                let item = manual("https://fixture.example/extra.pdf").unwrap();
                lib.edit(&root, |lib| lib.add(item))?;
            }
            "supplements_detail" => self.wait_visible(cx, "paper-label").await?,
            "supplements_toggle" => {
                let lib = Library::load(&crate::client_state_dir(), &self.paper_source(cx)?)?;
                ensure!(lib.figures.len() == 1 && lib.figures[0].label == "Fig. 2B"
                    && lib.figures[0].targets.len() == 1 && lib.figures[0].explain);
            }
            "supplements_open" => {
                self.wait_visible(cx, "paper-loaded").await?;
                self.capture(cx, "mcp-supplement.png")?;
                self.click(cx, "paper-back")?;
            }
            "away-from-bookmark" | "supplements_return" => {
                let lib = Library::load(&crate::client_state_dir(), &self.paper_source(cx)?)?;
                let expected = lib.back.context("bookmark")?.position.position();
                let start = Instant::now();
                loop {
                    let actual = self.update(cx, |v, _, cx| v.files_panes.main()?.read(cx).shot_reading_position(cx))?;
                    if actual.is_some_and(|p| if name == "away-from-bookmark" {
                        p.page != expected.page
                    } else {
                        p.page == expected.page && (p.y - expected.y).abs() < 0.005
                    }) { break }
                    ensure!(start.elapsed() < Duration::from_secs(5), "Reading position for {name}");
                    smol::Timer::after(Duration::from_millis(30)).await;
                }
            }
            "supplements_review" => self.wait_visible(cx, "paper-fetch").await?,
            "file_picker" | "folder_picker" | "file_create_dialog" => {
                ensure!(self.update(cx, |v, _, _| v.folder_picker.is_some())?);
                self.key(cx, "escape")?;
            }
            _ => {
                ensure!(self.update(cx, |_, w, cx| w.has_active_dialog(cx))?, "{name} dialog");
                match name {
                    "citation_select" => {
                        self.wait_visible(cx, "citation-result-1").await?;
                        self.capture(cx, "mcp-citation.png")?;
                    }
                    "citation_search" => self.wait_visible(cx, "citation-result-0").await?,
                    "citation_picker" => self.wait_visible(cx, "citation-picker").await?,
                    "citation_key" | "citation_locations" => self.wait_visible(cx, "citation-site-0").await?,
                    "citation_bibliography" => {
                        self.wait_visible(cx, "citation-literature-0").await?;
                        self.capture(cx, "mcp-bibliography.png")?;
                    }
                    "github_issues" => {
                        self.wait_visible(cx, "github-issue-fixture/stars-42").await?;
                        self.capture(cx, "mcp-issues.png")?;
                    }
                    _ => {}
                }
                self.update(cx, |_, w, cx| w.close_dialog(cx))?;
            }
        }
        Ok(())
    }
}
