mod arrows;
mod chat_diagrams;
mod chat_followup;
mod chat_links;
mod compaction;
mod document_rename;
mod editor;
mod files;
mod github;
mod history_profile;
mod literature;
mod restart;
mod sidebar_resize;
mod tabs;

use std::{
    cell::RefCell,
    net::SocketAddr,
    path::PathBuf,
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{Event, EventBody, Request, Response};
use gpui_kit::{
    px, AnyWindowHandle, AppContext as _, AsyncApp, Context, Entity, EntityInputHandler as _, Focusable as _,
    Keystroke, MouseDownEvent, MouseUpEvent, OperatingSystem, PlatformInput, Window,
    WindowingModes,
};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::{chat_settings::FastMode, composing, unexpected, window_options, wire, Client, Role};

pub(super) use history_profile::profile_legacy_history;
pub(super) use sidebar_resize::SidebarResizeLinks;

pub(super) fn run(
    output: PathBuf,
    address: SocketAddr,
    attachments: bool,
    editor: bool,
    rename: Option<bool>,
    document: Option<PathBuf>,
) -> Result<()> {
    use std::net::IpAddr;
    ensure!(
        address.ip() == IpAddr::from([127, 0, 0, 1]),
        "Expected an IPv4 loopback fixture"
    );
    let memo_restart = std::env::var(tabs::MEMO_RESTART_FIXTURE)
        .ok()
        .map(|value| serde_json::from_str(&value))
        .transpose()?;
    let restart_scratch = std::env::var_os(restart::SCRATCH).map(PathBuf::from);
    let saved = std::env::var(restart::SAVED)
        .ok()
        .map(|value| serde_json::from_str(&value))
        .transpose()?;
    let (legacy, editor_fixture) = match &document {
        Some(_) if rename.is_some() => (None, None),
        Some(_) if editor => {
            let root = PathBuf::from(std::env::var_os("FUZUKUE_SHOT_DOCUMENT_ROOT")
                .context("Missing editor fixture folder")?);
            (None, Some(editor::prepare_fixture(&root)?))
        }
        Some(path) => (Some(smol::block_on(tabs::seed_legacy_tab(address, path))?), None),
        None => (None, None),
    };
    let result = Rc::new(RefCell::new(None));
    let completed = result.clone();
    gpui_kit::platform::linux(WindowingModes::X11)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            let (handle, view) = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                super::appearance::restore(window, cx);
                let startup = if rename == Some(true) { None } else { document.clone() };
                cx.new(|cx| Client::new(address, startup, window, cx))
            })
            .expect("open fuzukue-client capture window");
            cx.spawn(async move |cx| {
                let runner = Runner {
                    handle: handle.into(),
                    view,
                    output,
                };
                let result = if std::env::var_os("FUZUKUE_SHOT_TAB_PROFILE").is_some() {
                    runner.profile_tab_switches(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_HISTORY_PROFILE").is_some() {
                    runner.profile_history(address, cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_DEV_UPDATE").is_some() {
                    runner.verify_dev_update(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_CLIENT_UPDATE").is_some() {
                    runner.verify_client_update(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_CONTEXT").is_some() {
                    runner.verify_compaction(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_RECONNECT").is_some() {
                    runner.verify_reconnect(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_CHAT_DIAGRAMS").is_some() {
                    runner.verify_chat_diagrams(cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_CHAT_FOLLOWUP").is_some() {
                    runner.verify_chat_followup(address, cx).await
                } else if std::env::var("FUZUKUE_SHOT_CHAT_LINKS").as_deref() == Ok("1") {
                    runner.verify_chat_links(cx).await
                } else if std::env::var("FUZUKUE_SHOT_FOLDER_ACTIONS").as_deref() == Ok("1") {
                    runner.verify_folder_actions(cx).await
                } else if std::env::var("FUZUKUE_SHOT_LITERATURE").as_deref() == Ok("1") {
                    runner.verify_literature(cx).await
                } else if std::env::var("FUZUKUE_SHOT_FILES").as_deref() == Ok("1") {
                    runner.verify_files(cx).await
                } else if let Some(fixture) = memo_restart {
                    runner.verify_memo_restart(fixture, cx).await
                } else if let Some(saved) = saved {
                    runner.verify_saved(address, saved, cx).await
                } else if let Some(scratch) = restart_scratch {
                    runner.verify_restart(scratch, cx).await
                } else if let Some(document) = document {
                    if let Some(restart) = rename {
                        runner.verify_document_rename(&document, restart, cx).await
                    } else if let Some(introduction) = editor_fixture {
                        runner.verify_editor_workspace(&introduction, cx).await
                    } else if let Some(legacy) = legacy {
                        runner.verify_tabs(address, &document, legacy, cx).await
                    } else {
                        Err(anyhow::anyhow!("Missing legacy tab"))
                    }
                } else if attachments {
                    runner.verify_attachments(address, cx).await
                } else if std::env::var_os("FUZUKUE_SHOT_CONNECTION_PICKER").is_some() {
                    super::connections::verify_startup(address, &runner.output, true, cx).await
                } else {
                    async {
                        super::connections::verify_startup(address, &runner.output, false, cx).await?;
                        runner.verify(address, cx).await
                    }.await
                };
                *completed.borrow_mut() = Some(result);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    let outcome = result
        .borrow_mut()
        .take()
        .context("Capture closed before verification finished")?;
    outcome
}

struct Runner {
    handle: AnyWindowHandle,
    view: Entity<Client>,
    output: PathBuf,
}

impl Runner {
    async fn verify_reconnect(&self, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::{ConversationBackend, Event, WorkerReport};
        self.wait(cx, "initial chats", |view| !view.fetching).await?;
        self.update(cx, |view, window, cx| view.load_threads(Some("観測ノート".into()), window, cx))?;
        self.wait(cx, "new chat", |view| view.transcript.is_some()).await?;
        self.update(cx, |view, _, cx| {
            for (index, body) in [
                EventBody::UserMessage {
                    client_request_id: "fixture".into(), text: "前回の観測記録を開いて".into(),
                    attachments: vec![], regenerates: None, steering: None,
                },
                EventBody::Progress {
                    text: "Front desk: Codex app-server stopped".into(),
                    worker_report: Some(WorkerReport::BackendDisconnected { backend: ConversationBackend::Codex }),
                },
                EventBody::TurnFinished { outcome: "failed".into() },
            ].into_iter().enumerate() {
                view.apply_transcript_event(Event { cursor: index as u64 + 1, body });
            }
            cx.notify();
        })?;
        self.wait_visible(cx, "reconnect-backend").await?;
        self.capture(cx, "reconnect-backend.png")?;
        self.click(cx, "reconnect-backend")?;
        self.wait(cx, "reconnected without sending input", |view| {
            view.transcript.as_ref().is_some_and(|t| t.reconnect.is_none() && !t.active && t.cursor == 3)
        }).await
    }

    async fn verify_dev_update(&self, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::enrollment::dev::Current;
        self.wait(cx, "initial tabs", |view| !view.tab_busy && !view.fetching).await?;
        self.click(cx, "title-add")?;
        self.click(cx, "new-thread")?;
        self.wait(cx, "new chat", |view| view.selected.is_some() && !view.tab_busy).await?;
        let mut offer = Current {
            commit: "0123456789abcdef".repeat(2) + "12345678",
            sha256: "a0b1c2d3e4f5abcd".repeat(4),
            size: 1234, promotion: 5, rollback: false,
        };
        let running = ("previous", "previous");
        let input = self.update(cx, |view, window, cx| {
            let input = view.drafts[view.selected.as_ref().unwrap()].input.clone();
            input.update(cx, |input, cx| input.set_value("まだ送っていないメッセージ", window, cx));
            view.client_update.dev.observe(running, Some(offer.clone()));
            cx.notify();
            input
        })?;
        self.capture(cx, "dev-update-available.png")?;
        self.click(cx, "dev-update-apply")?;
        self.assert_visible(cx, "dev-update-apply", false)?;
        self.capture(cx, "dev-update-deferred.png")?;
        ensure!(self.update(cx, |_, _, cx| input.read(cx).value() == "まだ送っていないメッセージ")?);
        self.click(cx, "dev-update-dismiss")?;
        self.click(cx, "dev-update-dismiss")?;
        self.update(cx, |view, _, cx| {
            view.client_update.dev.observe(running, None);
            view.client_update.dev.observe(running, Some(offer.clone()));
            cx.notify();
        })?;
        self.assert_visible(cx, "client-update-popup", false)?;
        offer.rollback = true;
        offer.promotion += 1;
        offer.commit = "76543210".repeat(5);
        offer.sha256 = "9876fedc".repeat(8);
        self.update(cx, |view, _, cx| {
            view.client_update.dev.observe(running, Some(offer));
            cx.notify();
        })?;
        self.capture(cx, "dev-update-rollback.png")?;
        self.click(cx, "dev-update-dismiss")?;
        // This fixture never connects to the Windows relay or opens a control directory.
        use fuzukue_server_protocol::enrollment::dev::control::{Detail, Hold, Phase, Progress};
        self.update(cx, |view, window, cx| {
            let peer = view.dev_hold(window, cx);
            assert_eq!(peer, Hold::Draft);
            view.developer = Some(crate::developer::Panel::remote());
            view.client_update.dev.snapshot = Some((Current {
                commit: "0123456789abcdef".repeat(2) + "12345678",
                sha256: "a0b1c2d3e4f5abcd".repeat(4),
                size: 1234, promotion: 7, rollback: false,
            }, Progress {
                phase: Phase::Idle, detail: None, ticket: [7; 16], challenge: [8; 16], completed: None,
                host: Hold::Offline, peer, work: true, commit: None, log: vec![], compiled: 0, errors: 0,
            }));
            cx.notify();
        })?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "dev-title")?;
        self.assert_visible(cx, "dev-head-request", true)?;
        for id in ["head", "sync", "previous", "pending"] {
            self.assert_visible(cx, id, false)?;
        }
        self.capture(cx, "dev-head-request.png")?;
        self.click(cx, "dev-head-request")?;
        ensure!(self.update(cx, |view, _, _| view.client_update.dev.requested())?);
        let saved = self.update(cx, |view, _, cx| {
            let snapshot = view.client_update.dev.snapshot.take();
            assert!(!view.client_update.dev.can_request());
            cx.notify();
            snapshot
        })?;
        self.capture(cx, "dev-head-relay-offline.png")?;
        self.update(cx, |view, _, cx| {
            view.client_update.dev.snapshot = saved;
            cx.notify();
        })?;
        for (phase, file) in [
            (Phase::Services, "dev-head-build.png"),
            (Phase::Waiting, "dev-head-wait.png"),
            (Phase::Idle, "dev-head-promoted.png"),
            (Phase::Failed, "dev-head-error.png"),
        ] {
            self.update(cx, |view, _, cx| {
                let notice = &mut view.client_update.dev;
                if phase == Phase::Failed {
                    let snapshot = notice.snapshot.take();
                    *notice = Default::default();
                    notice.snapshot = snapshot;
                }
                let (image, state) = notice.snapshot.as_mut().unwrap();
                state.phase = phase;
                state.completed = None;
                state.host = Hold::Saving;
                state.work = true;
                state.commit = Some("f28cc0a7".repeat(5));
                state.compiled = 125;
                state.errors = u32::from(phase == Phase::Failed);
                state.log = vec![Phase::Checking, Phase::Services];
                if phase == Phase::Idle {
                    image.promotion += 1;
                    image.commit = state.commit.take().unwrap();
                    state.completed = Some(state.ticket);
                    state.ticket = [9; 16];
                    state.host = Hold::Clear;
                    state.work = false;
                    state.log.clear();
                }
                cx.notify();
            })?;
            self.assert_visible(cx, "client-update-popup", false)?;
            self.capture(cx, file)?;
            if phase == Phase::Waiting {
                self.key(cx, "escape")?;
                self.assert_visible(cx, "client-update-popup", true)?;
                self.capture(cx, "dev-head-banner.png")?;
                self.click(cx, "title-main-menu")?;
                self.click(cx, "dev-title")?;
            }
        }
        self.update(cx, |view, window, cx| {
            let (_, mut state) = view.client_update.dev.snapshot.take().unwrap();
            state.phase = Phase::Waiting;
            state.errors = 0;
            state.host = view.dev_hold(window, cx);
            state.peer = Hold::Window;
            let mut host = crate::developer::Panel::fixture("ready", "", Some("origin/main"));
            host.progress = Some(state);
            view.developer = Some(host);
            cx.notify();
        })?;
        self.assert_visible(cx, "dev-head-request", false)?;
        self.assert_visible(cx, "sync", true)?;
        self.capture(cx, "dev-head-host.png")?;
        self.update(cx, |view, _, cx| {
            let state = view.developer.as_mut().unwrap().progress.as_mut().unwrap();
            state.detail = Some(Detail::RelayTimeout);
            state.host = Hold::Offline;
            state.peer = Hold::Offline;
            state.log = vec![Phase::Checking, Phase::Services, Phase::Client, Phase::Verify, Phase::Waiting];
            cx.notify();
        })?;
        self.capture(cx, "dev-head-relay-wait.png")?;
        self.update(cx, |view, _, cx| {
            let state = view.developer.as_mut().unwrap().progress.as_mut().unwrap();
            state.phase = Phase::Failed;
            state.detail = Some(Detail::RelayStopped);
            state.log.push(Phase::Failed);
            cx.notify();
        })?;
        self.capture(cx, "dev-head-relay-error.png")?;
        self.update(cx, |view, _, cx| {
            let state = view.developer.as_mut().unwrap().progress.as_mut().unwrap();
            state.phase = Phase::Local;
            state.detail = Some(Detail::IdentityRetry);
            cx.notify();
        })?;
        self.capture(cx, "dev-head-relay-local.png")?;
        self.key(cx, "escape")?;
        ensure!(self.update(cx, |_, _, cx| input.read(cx).value() == "まだ送っていないメッセージ")?);
        self.update(cx, |view, window, cx| {
            let id = view.selected.clone().unwrap();
            view.drafts.get_mut(&id).unwrap().action_pending = true;
            assert_eq!(view.dev_hold(window, cx), Hold::Saving);
            view.drafts.get_mut(&id).unwrap().action_pending = false;
            // A compaction from a background tab has not been acknowledged yet.
            view.pending_compactions = 1;
            assert_eq!(view.dev_hold(window, cx), Hold::Work);
            view.pending_compactions = 0;
            assert_eq!(view.dev_hold(window, cx), Hold::Draft);
            for state in ["queued", "running"] {
                view.set_open_work(serde_json::json!({"jobs":[{"state":state,"open":true}]}));
                assert_eq!(view.dev_hold(window, cx), Hold::Work);
            }
        })?;
        Ok(())
    }

    async fn verify_client_update(&self, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::{signed_update::LINUX_X64, update::{ClientIdentity, ClientUpdate}};
        self.wait(cx, "initial thread list", |view| !view.fetching).await?;
        self.update(cx, |view, _, cx| {
            let client = ClientIdentity {
                platform: LINUX_X64, sequence: 7, revision: "a".repeat(40), build_id: "a".repeat(40),
            };
            view.client_update.receive(&client, Response::UpdateAvailable { update: ClientUpdate {
                platform: client.platform, sequence: 8, revision: "b".repeat(40),
                sha256: "c".repeat(64), location: "fuzukue-client".into(),
            } })?;
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "client-update-available.png")?;
        self.update(cx, |view, _, _| {
            view.client_update.distribution = Some(self.output.clone());
        })?;
        self.click(cx, "client-update-apply")?;
        self.capture(cx, "client-update-deferred.png")?;
        self.click(cx, "client-update-dismiss")?;
        self.click(cx, "client-update-dismiss")?;
        self.assert_visible(cx, "client-update-popup", false)?;
        self.update(cx, |view, _, cx| {
            view.client_update.error = Some("SHA-256 mismatch for fuzukue-client".into());
            cx.notify();
        })?;
        self.capture(cx, "client-update-error.png")?;
        Ok(())
    }

    async fn verify(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        const NOTES: &str = "Does fuzukue-server keep the conversation history?";
        const REVIEW: &str = "The sidebar and composer are ready for review.";
        const MESSAGE: &str = "日本語の入力を確認";
        self.wait(cx, "initial thread list", |view| {
            !view.tab_busy && !view.fetching && view.list_error.is_none()
        })
        .await?;
        if std::env::var_os("FUZUKUE_SHOT_DIRECTORY_REVIEW").is_some() {
            use fuzukue_server_protocol::{Event, EventBody, PromptKind};
            self.click(cx, "title-add")?;
            self.click(cx, "new-thread")?;
            self.wait(cx, "new chat", |view| view.transcript.is_some() && !view.tab_busy).await?;
            let row = self.update(cx, |view, _, cx| {
                let transcript = view.transcript.as_ref().unwrap();
                let row = transcript.lines.len();
                view.apply_transcript_event(Event {
                    cursor: transcript.cursor + 1,
                    body: EventBody::WorkerPrompt {
                        job_id: "job-fixture".into(),
                        prompt_id: "directory-Writable-fixture".into(),
                        kind: PromptKind::Approval,
                        text: include_str!("../../../../tests/shots/mac-directory-review.txt").trim().into(),
                        approval_choices: None,
                    },
                });
                cx.notify();
                row
            })?;
            self.wait_visible(cx, &format!("worker-Approve-{row}")).await?;
            self.wait_visible(cx, &format!("worker-Decline-{row}")).await?;
            self.capture(cx, "mac-directory-review.png")?;
            return Ok(());
        }
        self.wait_visible(cx, "title-rate-limits").await?;
        ensure!(self.update(cx, |view, _, _| {
            let now = fuzukue_server_protocol::rate_limits::now();
            view.rate_limits.iter().filter_map(|limits| limits.tightest(now))
                .map(|window| window.remaining_percent).collect::<Vec<_>>() == [12, 72]
        })?, "Expected Claude and Codex headroom with a Claude warning");
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let target = window.shot_element_bounds("title-rate-limits").context("Missing rate-limit trigger")?;
            ensure!(target.size.width >= px(44.) && target.size.height >= px(44.), "Rate-limit touch target is too small");
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "fuzukue-client-rate-limits.png")?;
        self.tap(cx, "title-rate-limits")?;
        self.wait_visible(cx, "rate-limit-details").await?;
        self.capture(cx, "fuzukue-client-rate-limit-details.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "rate-limit-details", false)?;
        self.click(cx, "search-tabs")?;
        ensure!(self.update(cx, |view, _, _| view.sidebar_search.visible)?);
        self.click(cx, "search-tabs")?;
        ensure!(!self.update(cx, |view, _, _| view.sidebar_search.visible)?);
        self.key(cx, "ctrl-k")?;
        ensure!(self.update(cx, |view, _, _| view.sidebar_search.visible)?);
        self.capture(cx, "search-shortcut.png")?;
        self.key(cx, "ctrl-k")?;
        self.key(cx, "ctrl-o")?;
        self.wait_visible(cx, "folder-root-0").await?;
        self.capture(cx, "open-file-shortcut.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "folder-picker-0", false)?;
        self.click(cx, "title-add")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let chat = bounds("new-thread")?;
            let file = bounds("new-memo")?;
            let open = bounds("open-file")?;
            ensure!(chat.bottom() <= file.top() && file.bottom() <= open.top());
            ensure!([chat, file, open].iter().all(|item| item.size.height >= crate::sizes::TOUCH_TARGET));
            Ok::<_, anyhow::Error>(())
        })??;
        for id in ["choose-client-connection", "add-folder", "add-server-connection", "send-client-key"] {
            self.assert_visible(cx, id, false)?;
        }
        self.capture(cx, "dogfood-title-add-menu.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "title-add-menu", false)?;
        self.click(cx, "title-add")?;
        self.click(cx, "search-tabs")?;
        self.assert_visible(cx, "title-add-menu", false)?;
        ensure!(self.update(cx, |view, _, _| view.sidebar_search.visible)?);
        self.click(cx, "search-tabs")?;
        self.click(cx, "title-github")?;
        self.capture(cx, "dogfood-github-account.png")?;
        self.assert_visible(cx, "github-account-menu", true)?;
        self.click(cx, "title-settings")?;
        self.assert_visible(cx, "github-account-menu", false)?;
        ensure!(self.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.has_active_dialog(cx)
        })?);
        self.key(cx, "escape")?;
        ensure!(!self.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.has_active_dialog(cx)
        })?);
        self.click(cx, "title-main-menu")?;
        self.assert_visible(cx, "title-add", false)?;
        self.assert_visible(cx, "title-toggle-sidebar", false)?;
        self.tap(cx, "menu-file")?;
        self.assert_visible(cx, "add-folder", true)?;
        self.assert_visible(cx, "add-development-environment", false)?;
        self.tap(cx, "menu-file")?;
        self.assert_visible(cx, "main-menu-dropdown", false)?;
        // The pointer is still over File after the tap closed it, so move
        // away first: hovering another item reopens a dropdown while the bar
        // is open, and hovering back switches to File.
        self.hover(cx, "fuzukue-client-menu-connection")?;
        self.assert_visible(cx, "add-server-connection", true)?;
        self.hover(cx, "menu-file")?;
        self.assert_visible(cx, "add-folder", true)?;
        self.hover(cx, "fuzukue-client-menu-connection")?;
        self.assert_visible(cx, "add-folder", false)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let file = bounds("menu-file")?;
            let connection = bounds("fuzukue-client-menu-connection")?;
            let server = bounds("add-server-connection")?;
            ensure!(file.right() <= connection.left());
            ensure!(connection.bottom() <= server.top());
            ensure!([file, connection, server].iter().all(|item| {
                item.size.height >= crate::sizes::TOUCH_TARGET
                    && item.size.width >= crate::sizes::TOUCH_TARGET
            }));
            Ok::<_, anyhow::Error>(())
        })??;
        let connection_profile = tempfile::tempdir()?;
        let connection_file = connection_profile.path().join(super::connections::FILE_NAME);
        self.update(cx, |view, _, _| view.connection_file = connection_file.clone())?;
        self.click(cx, "add-server-connection")?;
        self.assert_visible(cx, "main-menu-bar", false)?;
        self.click(cx, "connection-name")?;
        self.update(cx, |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("Fixture server".into())))?;
        self.key(cx, "ctrl-v")?;
        self.click(cx, "connection-address")?;
        self.update(cx, |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(address.to_string())))?;
        self.key(cx, "ctrl-v")?;
        self.click(cx, "save-server-connection")?;
        let saved = std::fs::read_to_string(connection_file)?;
        ensure!(saved.contains("Fixture server") && saved.contains(&address.to_string()));
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-path")?;
        self.wait_visible(cx, "document-toryo:fixture-toryo").await?;
        self.click(cx, "document-toryo:fixture-toryo")?;
        let directory = std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?;
        self.click(cx, "environment-path")?;
        self.update(cx, |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(directory.clone())))?;
        self.key(cx, "ctrl-v")?;
        self.click(cx, "open-environment-path")?;
        self.wait_visible(cx, &format!("document-entry:{directory}/AGENTS.md")).await?;
        let hidden = format!("document-entry:{directory}/.gitignore");
        self.assert_visible(cx, &hidden, false)?;
        self.click(cx, "document-tree-options")?;
        self.click(cx, "document-tree-show-hidden")?;
        self.assert_visible(cx, &hidden, true)?;
        self.click(cx, "document-tree-options")?;
        self.click(cx, "document-tree-show-hidden")?;
        self.assert_visible(cx, &hidden, false)?;
        let notes = format!("{directory}/notes");
        let chapter = format!("{notes}/chapter2");
        let file = format!("{chapter}/field-notes.md");
        self.tap(cx, &format!("document-expand:{notes}"))?;
        self.wait_visible(cx, &format!("document-expand:{chapter}")).await?;
        self.click(cx, &format!("document-expand:{chapter}"))?;
        self.wait_visible(cx, &format!("document-entry:{file}")).await?;
        self.click(cx, &format!("document-expand:{notes}"))?;
        self.assert_visible(cx, &format!("document-entry:{file}"), false)?;
        self.click(cx, &format!("document-expand:{notes}"))?;
        self.wait_visible(cx, &format!("document-entry:{file}")).await?;
        self.click(cx, &format!("document-entry-menu:{file}"))?;
        self.wait_visible(cx, "document-menu-open").await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id: &str| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            ensure!(bounds(&format!("document-entry:{chapter}"))?.top()
                < bounds(&format!("document-entry:{notes}/chapter10"))?.top());
            for id in [format!("document-expand:{chapter}"), format!("document-entry:{file}"),
                format!("document-entry-menu:{file}"), "document-menu-reveal".into(), "document-menu-pin".into()] {
                let size = bounds(&id)?.size;
                ensure!(size.height >= crate::sizes::TOUCH_TARGET && size.width >= crate::sizes::TOUCH_TARGET);
            }
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dogfood-environment-file-browser.png")?;
        self.click(cx, "document-menu-copy-relative-path")?;
        ensure!(self.update(cx, |_, _, cx| cx.read_from_clipboard().and_then(|item| item.text()))?
            .as_deref() == Some("notes/chapter2/field-notes.md"));
        self.click(cx, &format!("document-entry-menu:{file}"))?;
        self.click(cx, "document-menu-reveal")?;
        let start = Instant::now();
        while self.assert_visible(cx, &format!("document-expand:{notes}"), false).is_err() {
            ensure!(start.elapsed() < Duration::from_secs(5), "Reveal did not open the containing folder");
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        self.wait_visible(cx, &format!("document-entry:{file}")).await?;
        self.key(cx, "escape")?;
        self.click(cx, "title-settings")?;
        self.wait_visible(cx, "default-permission-mode").await?;
        self.wait_visible(cx, "active-job-limit").await?;
        self.wait_visible(cx, "workspace-slots").await?;
        self.wait_visible(cx, "global-model-front-model").await?;
        self.wait_visible(cx, "resident-server").await?;
        self.capture(cx, "resident-server-settings.png")?;
        self.click(cx, "resident-server")?;
        self.capture(cx, "resident-server-settings-on.png")?;
        self.click(cx, "resident-server")?;
        self.capture(cx, "dogfood-chat-defaults.png")?;
        let scroll_to_sounds = |cx: &mut AsyncApp| -> Result<()> { cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let position = window
                .shot_element_bounds("global-settings-content")
                .context("Missing settings scroll area")?
                .center();
            window.dispatch_event(PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position,
                ..Default::default()
            }), cx);
            // Playback feedback can change the dialog height and scroll position.
            // Start at the top so the same search also works after that reflow.
            window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position,
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(10000.))),
                ..Default::default()
            }), cx);
            window.draw(cx).clear(cx);
            for _ in 0..12 {
                if ["notification-sounds", "test-notification-sound"].iter().all(|id| {
                    window.shot_element_bounds(id).is_some_and(|bounds| {
                        bounds.size.width >= crate::sizes::TOUCH_TARGET
                            && bounds.size.height >= crate::sizes::TOUCH_TARGET
                    })
                })
                {
                    return Ok(());
                }
                window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                    position,
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-100.))),
                    ..Default::default()
                }), cx);
                window.draw(cx).clear(cx);
            }
            bail!("Could not scroll to the sound settings")
        })? };
        scroll_to_sounds(cx)?;
        let sounds_enabled = self.update(cx, |view, _, cx| view.sound_setting.read(cx).enabled)?;
        self.click(cx, "notification-sounds")?;
        ensure!(self.update(cx, |view, _, cx| view.sound_setting.read(cx).enabled)? != sounds_enabled);
        self.capture(cx, "notification-sounds.png")?;
        self.click(cx, "test-notification-sound")?;
        ensure!(self.update(cx, |view, _, cx| {
            matches!(view.sound_setting.read(cx).playback, Some(super::alerts::Playback::Failed(_)))
        })?);
        self.capture(cx, "notification-sound-test.png")?;
        scroll_to_sounds(cx)?;
        self.click(cx, "notification-sounds")?;
        ensure!(self.update(cx, |view, _, cx| view.sound_setting.read(cx).enabled)? == sounds_enabled);
        self.capture(cx, "dogfood-global-settings.png")?;
        self.update(cx, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.close_dialog(cx);
        })?;
        if std::env::var_os("FUZUKUE_SHOT_SETTINGS_ONLY").is_some() {
            return Ok(());
        }
        let protocol = seed(address, "Protocol notes", NOTES).await?;
        let review = seed(address, "Design review", REVIEW).await?;
        self.search(cx, "").await?;
        self.wait(cx, "protocol thread in sidebar", |view| view.threads.iter().any(|thread| thread.id == protocol)).await?;
        self.find_thread(cx, &protocol).await?;
        self.wait(cx, "protocol thread history", |view| {
            rows_match(
                view,
                &protocol,
                &[
                    (Role::User, NOTES),
                    (Role::Reply, &format!("Fixture reply: {NOTES}")),
                ],
            )
        })
        .await?;
        self.find_thread(cx, &review).await?;
        self.wait(cx, "design thread history", |view| {
            rows_match(
                view,
                &review,
                &[
                    (Role::User, REVIEW),
                    (Role::Reply, &format!("Fixture reply: {REVIEW}")),
                ],
            )
        })
        .await?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("ja").expect("Japanese locale");
            let now = 10_000_000;
            view.work_watch = None;
            view.set_open_work(serde_json::json!({
                "server_now_ms":now,
                "context_used_percent":42,
                "todos":[{"id":1,"text":"設定画面の表示を直す","state":"todo"},
                         {"id":2,"text":"ログの確認","state":"doing"}],
                "jobs":[{"id":"job-fixture","text":"ログを調べる","state":"running","workspace":"fixture","todo_ids":[2],
                         "started_at_ms":now - 720_000,"plan_progress":[1,3],"activity":{"kind":"edit","file":"jobs.rs"}},
                        {"id":"job-draft","text":"設定画面の表示を直す","state":"draft","workspace":"fixture"},
                        {"id":"job-queued","text":"ジョブの成果を取り込む","state":"queued",
                         "resolves_job":"job-stopped","todo_ids":[2]},
                        {"id":"job-running","text":"レポートを作成する","state":"running","started_at_ms":now - 3_900_000},
                        {"id":"job-approval","text":"検証を実行する","state":"approval","approval_since_ms":now - 300_000},
                        {"id":"job-completed","text":"参照先を確認する","state":"completed","open":false,"completed_duration_ms":720_000},
                        {"id":"job-stopped","text":"ジョブの成果を取り込む","state":"failed","open":false,
                         "integration":{"status":"stopped","after":3,"reason":"マージ競合の解消が必要です。"}}]
            }));
            cx.notify();
        })?;
        ensure!(self.update(cx, |view, _, _| view.right_area.is_none())?, "Work must be closed by default");
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("work-item-0").is_none(),
                "work items must stay out of the chat until the pane is opened");
            check_chat_status_layout(window, false)?;
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "fuzukue-client-work-closed.png")?;
        let saved_post = self.update(cx, |view, _, cx| {
            view.open_work["context_used_percent"] = serde_json::json!(85);
            let draft = view.drafts.get_mut(&review).expect("review draft");
            let saved = draft.post.take();
            draft.post = Some(super::Post {
                id: "status-layout-fixture".into(), text: String::new(), attachment_ids: Vec::new(),
                sending: true, started: Instant::now(),
            });
            cx.notify();
            saved
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            check_chat_status_layout(window, true)
        })??;
        let status_wide = self.update(cx, |_, window, _| window.viewport_size())?;
        self.update(cx, |_, window, _| window.resize(gpui_kit::size(px(560.), px(690.))))?;
        let resize_started = Instant::now();
        while self.update(cx, |_, window, _| window.viewport_size().width >= px(700.))? {
            ensure!(resize_started.elapsed() < Duration::from_secs(5), "The narrow status layout did not open");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let add = window.shot_element_bounds("title-add").context("Missing add button")?;
            let search = window.shot_element_bounds("search-tabs").context("Missing search button")?;
            ensure!(add.right() <= search.left(), "Narrow title bar buttons overlap");
            check_chat_status_layout(window, true)
        })??;
        self.capture(cx, "fuzukue-client-status-narrow.png")?;
        let (transcript, work) = self.update(cx, |view, _, cx| {
            let mut active = super::Transcript::default();
            active.apply(Event { cursor: 1, body: EventBody::UserMessage {
                client_request_id: "shot-active-tasks".into(),
                text: "Review the sample design".into(), attachments: vec![],
                regenerates: None, steering: None,
            }});
            let (reviewing, preparing, completed, worker) = if view.locale == Locale::JAPANESE {
                ("設計の例を照合する", "変更案をまとめる", "確認項目を整理する", "参考例を見直す")
            } else {
                ("Check the design examples", "Draft the changes", "List the review criteria", "Review reference examples")
            };
            active.apply(Event { cursor: 2, body: EventBody::WorkerStatus {
                job_id: "review-worker".into(), workspace: "sample".into(),
                status: "running".into(), title: Some(worker.into()), model: None,
            }});
            let transcript = view.transcript.replace(active);
            let work = view.open_work.clone();
            view.drafts.get_mut(&review).unwrap().post = None;
            let mut fixture = work.clone();
            fixture["desk"] = serde_json::json!({"cursor":1, "request_id":"shot-active-tasks", "tasks":{
                "plan":[{"step":reviewing,"status":"inProgress"},
                        {"step":preparing,"status":"pending"},
                        {"step":completed,"status":"completed"}],
                "activities":[["search",1]]
            }});
            fixture["jobs"] = serde_json::json!([{"id":"review-worker","state":"approval","open":true}]);
            view.set_open_work(fixture);
            cx.notify();
            (transcript, work)
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            check_chat_status_layout(window, true)?;
            let panel = window.shot_element_bounds("turn-tasks").context("Missing active tasks")?;
            let strip = window.shot_element_bounds("chat-status-row").context("Missing status strip")?;
            ensure!(panel.bottom() <= strip.top(), "Tasks must leave the composer controls reachable");
            for index in 0..5 {
                let row = window.shot_element_bounds(&format!("turn-task-{index}"))
                    .context("Missing task row")?;
                ensure!(row.left() >= strip.left() && row.right() <= strip.right(),
                    "Task row must fit the narrow composer");
            }
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "fuzukue-client-thinking-tasks-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.transcript = transcript;
            view.set_open_work(work);
            cx.notify();
        })?;
        self.update(cx, |view, window, cx| {
            view.drafts.get_mut(&review).expect("review draft").post = saved_post;
            view.open_work["context_used_percent"] = serde_json::json!(42);
            window.resize(status_wide);
            cx.notify();
        })?;
        let resize_started = Instant::now();
        while self.update(cx, |_, window, _| window.viewport_size().width < status_wide.width)? {
            ensure!(resize_started.elapsed() < Duration::from_secs(5), "The wide status layout did not return");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        self.click(cx, "chat-settings")?;
        self.wait_visible(cx, "chat-settings-content").await?;
        self.capture(cx, "fuzukue-client-status-settings.png")?;
        self.key(cx, "escape")?;
        self.click(cx, "work-toggle")?;
        self.wait(cx, "open work pane", |view| view.right_area == Some(super::RightArea::Progress)).await?;
        self.click(cx, "work-toggle")?;
        self.wait(cx, "close work pane with toggle", |view| view.right_area.is_none()).await?;
        self.click(cx, "work-toggle")?;
        self.wait(cx, "reopen work pane", |view| view.right_area == Some(super::RightArea::Progress)).await?;
        smol::Timer::after(Duration::from_millis(100)).await;
        self.capture(cx, "fuzukue-client-open-work.png")?;
        self.wait_visible(cx, "work-resolution-2").await?;
        self.capture(cx, "fuzukue-client-conflict-resolution.png")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds("work-scroll")
                .context("Missing work overview")?.center();
            window.dispatch_event(PlatformInput::MouseMove(gpui_kit::MouseMoveEvent { position, ..Default::default() }), cx);
            window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position, delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-10000.))),
                ..Default::default()
            }), cx);
            window.draw(cx).clear(cx);
            Ok::<_, anyhow::Error>(())
        })??;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let viewport = window.shot_element_bounds("work-scroll").context("Missing work overview")?;
            let card = window.shot_element_bounds("work-item-6").context("Missing stopped job card")?;
            ensure!(card.top() >= viewport.top() && card.bottom() <= viewport.bottom(),
                "Stopped job card must be fully visible");
            let bounds = window.shot_element_bounds("retry-integration-job-stopped")
                .context("Stopped job must show its retry button")?;
            ensure!(bounds.size.height >= px(44.), "Retry button must be at least 44 px tall");
            let divider = window.shot_element_bounds("right-pane-divider").context("Missing right pane divider")?;
            ensure!(divider.size.width >= px(12.));
            let target = window.shot_element_bounds("work-close").context("Missing work-close")?;
            ensure!(target.size.height >= px(44.) && target.size.width >= px(44.));
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "fuzukue-client-integration-stopped.png")?;
        self.verify_references(address, cx).await?;
        self.click_view_item(cx, "inbox")?;
        self.capture(cx, "fuzukue-client-inbox.png")?;
        self.verify_github(cx).await?;
        self.update(cx, |view, _, cx| {
            view.document_error = Some("Fixture notice".into());
            cx.notify();
        })?;
        self.capture(cx, "fuzukue-client-notice.png")?;
        smol::Timer::after(Duration::from_millis(3600)).await;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("minor-notice").is_none());
            Ok::<_, anyhow::Error>(())
        })??;
        self.update(cx, |view, _, cx| { view.document_error = None; cx.notify(); })?;
        self.click(cx, "work-toggle")?;
        ensure!(self.update(cx, |view, _, _| view.right_area == Some(super::RightArea::Progress))?,
            "Work toggle must switch the right pane to progress");
        let saved_work = self.update(cx, |view, _, _| view.open_work.clone())?;
        self.update(cx, |view, _, cx| {
            view.set_open_work(serde_json::json!({"jobs": (0..5000).map(|i| serde_json::json!({"text": format!("Synthetic job {i}")})).collect::<Vec<_>>() }));
            cx.notify();
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            let started = Instant::now();
            window.draw(cx).clear(cx);
            eprintln!("work-pane synthetic 5000 jobs draw: {:?}", started.elapsed());
            ensure!(window.shot_element_bounds("work-item-4950").is_some(), "newest page should render");
            ensure!(window.shot_element_bounds("work-item-0").is_none(), "older pages must not render");
            let mounted = (4950..5000)
                .filter(|index| window.shot_element_bounds(&format!("work-item-{index}")).is_some())
                .count();
            eprintln!("work-pane visible job cards: {mounted}");
            ensure!(mounted < 50, "offscreen cards must stay unmounted");
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "fuzukue-client-work-large.png")?;
        cx.update_window(self.handle, |_, window, cx| {
            let position = window.shot_element_bounds("work-scroll").unwrap().center();
            let started = Instant::now();
            window.dispatch_event(PlatformInput::MouseMove(gpui_kit::MouseMoveEvent { position, ..Default::default() }), cx);
            window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position, delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-10000.))),
                ..Default::default()
            }), cx);
            window.draw(cx).clear(cx);
            eprintln!("work-pane synthetic scroll and draw: {:?}", started.elapsed());
        })?;
        self.capture(cx, "fuzukue-client-work-large-scrolled.png")?;
        self.update(cx, |view, _, cx| {
            let mut work = std::mem::take(&mut view.open_work);
            let jobs = work["jobs"].as_array_mut().unwrap();
            jobs.extend((5000..5003).map(|i| serde_json::json!({"text": format!("Synthetic job {i}")})));
            view.set_open_work(work);
            view.work_overview.scroll_to_end();
            cx.notify();
        })?;
        self.click(cx, "work-items-older")?;
        ensure!(self.update(cx, |view, _, _| view.work_items_page)? == 1, "older button must change page");
        self.click(cx, "work-items-newer")?;
        ensure!(self.update(cx, |view, _, _| view.work_items_page)? == 0, "newer button must return to latest page");
        self.update(cx, |view, _, cx| { view.work_items_page = 100; cx.notify(); })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds("work-scroll").unwrap().center();
            window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position, delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(10000.))),
                ..Default::default()
            }), cx);
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("work-item-0").is_some(), "oldest page should remain accessible");
            ensure!(window.shot_element_bounds("work-item-2").is_some(), "all three jobs on the last page must render");
            ensure!(window.shot_element_bounds("work-item-5002").is_none(), "newest page must be unmounted");
            Ok::<_, anyhow::Error>(())
        })??;
        self.update(cx, |view, _, cx| { view.set_open_work(saved_work); view.work_items_page = 0; cx.notify(); })?;
        let wide = self.update(cx, |_, window, _| window.viewport_size())?;
        self.update(cx, |_, window, _| window.resize(gpui_kit::size(gpui_kit::px(760.), gpui_kit::px(690.))))?;
        let resize_started = Instant::now();
        while !self.update(cx, |_, window, _| window.viewport_size().width < gpui_kit::px(960.))? {
            ensure!(resize_started.elapsed() < Duration::from_secs(5), "The narrow work sheet did not open");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        smol::Timer::after(Duration::from_millis(100)).await;
        self.capture(cx, "fuzukue-client-work-narrow.png")?;
        self.click(cx, "work-close")?;
        self.update(cx, |_, window, _| window.resize(wide))?;
        self.history_baseline(cx).await?;
        self.update(cx, |view, _, cx| {
            view.set_open_work(serde_json::Value::Null);
            view.locale = std::env::var("FUZUKUE_HARNESS_LANG")
                .ok()
                .and_then(|tag| fuzukue_i18n::Locale::supported(&tag))
                .unwrap_or_else(|| fuzukue_i18n::Locale::supported("en").expect("English locale"));
            cx.notify();
        })?;
        self.capture(cx, "fuzukue-client-thread-switch.png")?;
        self.update(cx, |view, _, cx| {
            view.developer = Some(crate::developer::Panel::fixture("running", "", Some("origin/main")));
            cx.notify();
        })?;
        self.assert_visible(cx, "developer-menu", false)?;
        self.capture(cx, "developer-chat.png")?;
        self.assert_visible(cx, "sidebar-new-chat", false)?;
        self.assert_visible(cx, "sidebar-new-memo", false)?;
        self.assert_visible(cx, "sidebar-search", false)?;
        self.assert_visible(cx, "client-title-bar", true)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let menu = bounds("title-main-menu")?;
            let sidebar = bounds("title-toggle-sidebar")?;
            let add = bounds("title-add")?;
            ensure!(menu.right() <= sidebar.left() && sidebar.right() <= add.left());
            ensure!(sidebar.size.width >= crate::sizes::TOUCH_TARGET);
            ensure!(sidebar.size.height >= crate::sizes::TOUCH_TARGET);
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "title-main-menu")?;
        self.assert_visible(cx, "main-menu-bar", true)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("open-tabs").is_some());
            ensure!(window.shot_element_bounds("tab-0").is_some());
            ensure!(window.shot_element_bounds("tab-1").is_some());
            for index in 0..self.view.read(cx).tabs.len() {
                let bounds = |part: &str| window.shot_element_bounds(&format!("tab-{part}-{index}"))
                    .with_context(|| format!("Missing tab {index} {part}"));
                let icon = bounds("icon")?;
                let title = bounds("title")?;
                let button = window.shot_element_bounds(&format!("tab-{index}"))
                    .with_context(|| format!("Missing tab {index}"))?;
                ensure!(icon.size.width >= px(20.) && title.size.width > px(0.)
                    && icon.left() >= button.left() && title.right() <= button.right(),
                    "Tab {index} must leave visible space for its icon and title");
            }
            ensure!(window.shot_element_bounds("chat-title").is_none());
            let menu = window.shot_element_bounds("main-menu-bar").context("Missing menu bar")?;
            let history = window.shot_element_bounds("history").context("Missing conversation")?;
            let title = window.shot_element_bounds("client-title-bar").context("Missing title bar")?;
            ensure!(menu.top() == title.top() && menu.bottom() == title.bottom());
            ensure!(history.top() == title.bottom(), "Unexpected gap above the conversation");
            ensure!(window.shot_element_bounds("chat-status-row").is_some());
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "dev-title")?;
        self.assert_visible(cx, "developer-menu", true)?;
        self.capture(cx, "developer-menu.png")?;
        self.hover(cx, "menu-file")?;
        self.assert_visible(cx, "developer-menu", false)?;
        self.assert_visible(cx, "add-folder", true)?;
        self.update(cx, |view, _, cx| {
            view.developer = None;
            cx.notify();
        })?;
        self.capture(cx, "dogfood-menu-tabs-visible.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "main-menu-bar", false)?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-view")?;
        self.click(cx, "toggle-sidebar")?;
        self.assert_visible(cx, "open-tabs", false)?;
        self.assert_visible(cx, "main-menu-bar", false)?;
        self.assert_visible(cx, "title-toggle-sidebar", true)?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-view")?;
        self.capture(cx, "dogfood-menu-tabs-hidden.png")?;
        self.click(cx, "title-main-menu")?;
        self.assert_visible(cx, "main-menu-bar", false)?;
        self.click(cx, "title-main-menu")?;
        self.click(cx, "title-drag")?;
        self.assert_visible(cx, "main-menu-bar", false)?;
        self.key(cx, "ctrl-b")?;
        self.assert_visible(cx, "open-tabs", true)?;
        self.click(cx, "tab-menu-1")?;
        self.assert_visible(cx, "tab-menu-rename", true)?;
        self.click(cx, "title-settings")?;
        self.assert_visible(cx, "tab-menu-rename", false)?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "tab-menu-rename", false)?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id| window.shot_element_bounds(id).with_context(|| format!("Missing {id}"));
            let title = bounds("client-title-bar")?;
            let buttons = ["search-tabs", "title-github", "title-settings", "minimize", "maximize", "close"]
                .map(bounds).into_iter().collect::<Result<Vec<_>>>()?;
            ensure!(buttons.windows(2).all(|pair| pair[0].right() <= pair[1].left()));
            ensure!(buttons.iter().all(|button| f32::from(title.center().y - button.center().y).abs() <= 1.));
            let gap = bounds("history")?.top() - title.bottom();
            ensure!(f32::from(gap).abs() <= 1., "Conversation did not move up: {gap:?}");
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dogfood-unified-title-bar.png")?;
        self.verify_sidebar_resize(cx).await?;
        self.verify_arrows(cx).await?;

        self.update(cx, |view, window, cx| {
            let input = &view.drafts[&review].input;
            input.read(cx).focus_handle(cx).focus(window, cx);
            input.update(cx, |input, cx| {
                let end = MESSAGE.encode_utf16().count();
                input.replace_and_mark_text_in_range(None, MESSAGE, Some(end..end), window, cx);
            });
        })?;
        self.key(cx, "enter")?;
        self.key(cx, "ctrl-enter")?;
        self.update(cx, |view, window, cx| {
            let draft = &view.drafts[&review];
            ensure!(
                composing(&draft.input, window, cx),
                "Enter cleared the marked text"
            );
            ensure!(draft.post.is_none(), "Enter posted marked text");
            Ok::<_, anyhow::Error>(())
        })??;
        ensure!(
            posted_messages(address, &review).await? == [REVIEW],
            "Marked text reached the fixture"
        );
        self.capture(cx, "fuzukue-client-ime.png")?;
        self.update(cx, |view, window, cx| {
            view.drafts[&review]
                .input
                .update(cx, |input, cx| input.unmark_text(window, cx));
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            self.view.update(cx, |view, cx| {
                view.send(window, cx);
                ensure!(view.drafts[&review].post.as_ref().is_some_and(|post| post.sending));
                ensure!(view.transcript.as_ref().is_some_and(|t| !t.active));
                Ok::<_, anyhow::Error>(())
            })?;
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("chat-status").is_some(),
                "Sending must show an activity indicator before the server can reply");
            Ok::<_, anyhow::Error>(())
        })??;
        self.assert_visible(cx, "tab-menu-rename", false)?;
        self.capture(cx, "fuzukue-client-thinking-before-reply.png")?;
        self.assert_visible(cx, "turn-tasks", false)?;

        let initial_reply = format!("Fixture reply: {REVIEW}");
        self.wait(cx, "first reply delta", |view| {
            rows_match(
                view,
                &review,
                &[
                    (Role::User, REVIEW),
                    (Role::Reply, &initial_reply),
                    (Role::User, MESSAGE),
                    (Role::Reply, "Fixture reply: "),
                ],
            ) && view.transcript.as_ref().is_some_and(|t| t.active)
        })
        .await?;
        self.capture(cx, "fuzukue-client-streaming.png")?;
        let final_reply = format!("Fixture reply: {MESSAGE}");
        let expected = [
            (Role::User, REVIEW),
            (Role::Reply, initial_reply.as_str()),
            (Role::User, MESSAGE),
            (Role::Reply, final_reply.as_str()),
        ];
        self.wait(cx, "completed reply", |view| {
            rows_match(view, &review, &expected)
                && view.transcript.as_ref().is_some_and(|t| !t.active)
        })
        .await?;
        self.find_thread(cx, &protocol).await?;
        self.wait(cx, "return to protocol thread", |view| {
            view.selected.as_deref() == Some(&protocol) && view.transcript.is_some()
        })
        .await?;
        self.find_thread(cx, &review).await?;
        self.wait(cx, "reloaded design history", |view| {
            rows_match(view, &review, &expected)
        })
        .await?;
        let draft_is_empty = self.update(cx, |view, _, cx| {
            view.drafts[&review].input.read(cx).value().is_empty()
        })?;
        ensure!(
            draft_is_empty,
            "The confirmed post still occupies the composer"
        );
        ensure!(
            posted_messages(address, &review).await? == [REVIEW, MESSAGE],
            "Expected one committed post"
        );
        self.capture(cx, "fuzukue-client-history.png")?;

        let pending = seed(address, "Pending question", "[question] replay").await?;
        let mut stream = wire::Connection::open(
            address,
            &Request::Subscribe {
                thread_id: pending.clone(),
                after: 0,
            },
        )
        .await?;
        let saved = match stream.receive().await? {
            Response::Event { thread_id, event }
                if thread_id == pending && matches!(event.body, EventBody::UserMessage { .. }) =>
            {
                event.cursor
            }
            response => return Err(unexpected(response)),
        };
        drop(stream);
        // The fixture remains active while the subscription is disconnected.
        smol::Timer::after(Duration::from_millis(500)).await;
        let history = match wire::command(
            address,
            &Request::GetThread {
                thread_id: pending.clone(),
            },
        )
        .await?
        {
            Response::Thread { thread } => thread,
            response => return Err(unexpected(response)),
        };
        ensure!(
            history.active && history.pending.is_some(),
            "Fixture did not stay pending"
        );
        let mut stream = wire::Connection::open(
            address,
            &Request::Subscribe {
                thread_id: pending.clone(),
                after: saved,
            },
        )
        .await?;
        let mut cursor = saved;
        let mut job = false;
        let mut conversation = false;
        loop {
            match stream.receive().await? {
                Response::Event { thread_id, event } if thread_id == pending => {
                    ensure!(event.cursor == cursor + 1, "Replay cursor gap");
                    cursor = event.cursor;
                    job |= matches!(
                        event.body,
                        EventBody::JobLinked { .. } | EventBody::Progress { .. }
                    );
                    conversation |= matches!(event.body, EventBody::ReplyDelta { .. });
                    if matches!(event.body, EventBody::Question { .. }) {
                        break;
                    }
                }
                response => return Err(unexpected(response)),
            }
        }
        ensure!(
            job && conversation,
            "Replay omitted job or conversation events"
        );
        drop(stream);

        self.search(cx, "").await?;
        self.wait(cx, "pending thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == pending)
        })
        .await?;
        self.find_thread(cx, &pending).await?;
        self.wait(cx, "pending question", |view| {
            view.selected.as_deref() == Some(&pending)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        self.capture(cx, "fuzukue-client-question.png")?;
        self.update(cx, |view, window, cx| {
            let input = &view.drafts[&pending].input;
            input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "はい", Some(2..2), window, cx);
            });
        })?;
        self.key(cx, "ctrl-enter")?;
        self.update(cx, |view, window, cx| {
            ensure!(
                composing(&view.drafts[&pending].input, window, cx),
                "Answer cleared marked text"
            );
            ensure!(
                !view.drafts[&pending].action_pending,
                "Answer sent marked text"
            );
            view.drafts[&pending]
                .input
                .update(cx, |input, cx| input.unmark_text(window, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "send")?;
        self.wait(cx, "answered question and fixture result link", |view| {
            view.selected.as_deref() == Some(&pending)
                && view.transcript.as_ref().is_some_and(|t| {
                    !t.active && t.pending.is_none()
                        && t.lines.iter().any(|line| line.result_id.as_deref() == Some("fixture-result"))
                })
        })
        .await?;

        let result_index = self.update(cx, |view, _, _| {
            view.transcript
                .as_ref()
                .and_then(|t| t.lines.iter().position(|line| line.result_id.as_deref() == Some("fixture-result")))
        })?.context("Answered question transcript lost its fixture result link")?;
        self.click(cx, &format!("result-{result_index}"))?;
        self.wait(cx, "result content", |view| {
            view.results
                .get(&(pending.clone(), "fixture-result".into()))
                .is_some_and(|text| text.contains("Fixture result content"))
        })
        .await?;
        self.capture(cx, "fuzukue-client-result.png")?;

        let missing = seed(address, "Missing result", "[missing-result]").await?;
        self.search(cx, "").await?;
        self.wait(cx, "missing result thread", |view| {
            view.threads.iter().any(|t| t.id == missing)
        })
        .await?;
        self.find_thread(cx, &missing).await?;
        self.wait(cx, "missing result link", |view| {
            view.selected.as_deref() == Some(&missing)
                && view.transcript.as_ref().is_some_and(|t| {
                    t.lines
                        .iter()
                        .any(|line| line.result_id.as_deref() == Some("missing-result"))
                })
        })
        .await?;
        let result_index = self.update(cx, |view, _, _| {
            view.transcript
                .as_ref()
                .and_then(|t| t.lines.iter().position(|line| line.result_id.as_deref() == Some("missing-result")))
        })?.context("Missing-result transcript lost its result link")?;
        self.click(cx, &format!("result-{result_index}"))?;
        self.wait(cx, "result not found", |view| {
            view.results
                .get(&(missing.clone(), "missing-result".into()))
                .is_some_and(|text| text.contains("not_found") && text.contains("Result not found"))
        })
        .await?;
        self.capture(cx, "fuzukue-client-result-not-found.png")?;

        let approval = seed(address, "Pending approval", "[approval] review").await?;
        self.search(cx, "").await?;
        self.wait(cx, "approval thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == approval)
        })
        .await?;
        self.find_thread(cx, &approval).await?;
        self.wait(cx, "pending approval", |view| {
            view.selected.as_deref() == Some(&approval)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        self.capture(cx, "fuzukue-client-approval.png")?;
        self.click(cx, "decline")?;
        self.wait(cx, "declined approval", |view| {
            view.selected.as_deref() == Some(&approval)
                && view.transcript.as_ref().is_some_and(|t| !t.active && t.pending.is_none()
                    && t.lines.iter().any(|line| line.text == "denied"))
        })
        .await?;

        let cancelled = seed(address, "Cancel pending job", "[question] cancel").await?;
        self.search(cx, "").await?;
        self.wait(cx, "cancel thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == cancelled)
        })
        .await?;
        self.find_thread(cx, &cancelled).await?;
        self.wait(cx, "cancel pending job", |view| {
            view.selected.as_deref() == Some(&cancelled)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.pending.is_some())
        })
        .await?;
        // Clearing the answer exposes Stop in the same composer slot.
        self.assert_visible(cx, "send", false)?;
        self.click(cx, "stop")?;
        self.wait(cx, "cancelled job", |view| {
            view.selected.as_deref() == Some(&cancelled)
                && view.transcript.as_ref().is_some_and(|t| !t.active && t.pending.is_none()
                    && t.lines.iter().any(|line| line.text == "Cancelled"))
        })
        .await?;
        let delegated = seed(address, "Delegated review", "Review the example").await?;
        self.search(cx, "").await?;
        self.wait(cx, "delegated thread in sidebar", |view| {
            view.threads.iter().any(|t| t.id == delegated)
        }).await?;
        self.find_thread(cx, &delegated).await?;
        self.wait(cx, "idle desk with a running job", |view| {
            view.selected.as_deref() == Some(&delegated)
                && view.transcript.as_ref().is_some_and(|t| {
                    !t.active && t.lines.iter().any(|line| line.text.ends_with(view.locale.text("fuzukue-client-delegation-running")) && line.text.contains("fixture-model"))
                        && t.job_progress.get("job-a7b1c83d").is_some_and(|job| job.estimate == Some((2, 3)))
                })
        }).await?;
        self.capture(cx, "fuzukue-client-job-running.png")?;
        self.update(cx, |view, _, cx| {
            use fuzukue_server_protocol::{Event, EventBody, WorkerReport};
            view.work_watch = None;
            view.set_open_work(serde_json::json!({
                "todos": [{"id":1,"text":"Review notes","state":"doing"}],
                "jobs": [{"id":"job-a7b1c83d","text":"Review the example\nCheck the references.","state":"running","workspace":"fixture","model":"fixture-model","todo_ids":[1]}]
            }));
            let transcript = view.transcript.as_mut().unwrap();
            let report = WorkerReport::Activity { job_id: "job-a7b1c83d".into(), tool: Some("Shell".into()),
                tool_id: Some("fixture-tool".into()), completed: None, total_steps: None, completed_steps: None };
            let command = WorkerReport::AllowedCommand { job_id: "job-a7b1c83d".into(), command: "cargo test".into() };
            let cursor = transcript.cursor;
            for report in [report, command] {
                transcript.apply(Event { cursor: transcript.cursor + 1,
                    body: EventBody::Progress { text: String::new(), worker_report: Some(report) } });
            }
            transcript.cursor = cursor;
            cx.notify();
        })?;
        self.click(cx, "work-toggle")?;
        self.wait(cx, "work pane with milestone", |view| view.right_area == Some(super::RightArea::Progress)).await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("work-overall-estimate").is_some());
            ensure!(window.shot_element_bounds("todo-card-0").is_some());
            ensure!(window.shot_element_bounds("todo-detail-0").is_some());
            ensure!(window.shot_element_bounds("work-item-0").is_none());
            ensure!(window.shot_element_bounds("job-progress-detail").is_none());
            ensure!(window.shot_element_bounds("work-overall-unknown").is_none());
            Ok::<_, anyhow::Error>(())
        })??;
        ensure!(self.update(cx, |view, _, _| {
            view.work_overall_estimate(view.open_work["jobs"].as_array().unwrap())
        })? == Some((2, 3)), "overall progress must use the running job's milestone");
        self.capture(cx, "fuzukue-client-worker-milestone.png")?;
        self.update(cx, |view, _, cx| {
            use fuzukue_server_protocol::{Event, EventBody, PromptKind};
            let transcript = view.transcript.as_mut().unwrap();
            let cursor = transcript.cursor;
            transcript.apply(Event { cursor: cursor + 1, body: EventBody::WorkerPrompt {
                job_id: "job-a7b1c83d".into(), prompt_id: "fixture-worker-approval".into(),
                kind: PromptKind::Approval, text: "Run the full test suite".into(), approval_choices: None,
            }});
            transcript.cursor = cursor;
            cx.notify();
        })?;
        self.capture(cx, "dogfood-progress-pending.png")?;
        self.update(cx, |view, _, cx| {
            use fuzukue_server_protocol::{Event, EventBody};
            let transcript = view.transcript.as_mut().unwrap();
            let cursor = transcript.cursor;
            transcript.apply(Event { cursor: cursor + 1, body: EventBody::ApprovalDecided {
                prompt_id: "fixture-worker-approval".into(), approved: false,
            }});
            transcript.cursor = cursor;
            cx.notify();
        })?;
        self.capture(cx, "dogfood-progress-denied.png")?;
        self.click(cx, "todo-detail-0")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("job-progress-detail").is_some());
            ensure!(window.shot_element_bounds("todo-card-0").is_none());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dogfood-progress-job-detail.png")?;
        self.click(cx, "work-back")?;
        self.update(cx, |view, window, cx| {
            view.drafts[&delegated].input.update(cx, |input, cx| {
                input.set_value("Any progress?", window, cx);
            });
        })?;
        self.click(cx, "send")?;
        self.wait(cx, "worker completion as a separate desk reply", |view| {
            view.transcript.as_ref().is_some_and(|t| {
                !t.active
                    && t.lines.iter().any(|line| line.text.ends_with(view.locale.text("fuzukue-client-delegation-completed")))
                    && t.lines.last().is_some_and(|line| line.text == "The review has no reported outcome.")
                    && t.lines.iter().any(|line| line.text == view.locale.text("fuzukue-client-outcome-unreported"))
            })
        }).await?;
        self.capture(cx, "fuzukue-client-worker-outcome.png")?;
        self.click(cx, "work-close")?;
        self.capture(cx, "fuzukue-client-job-completed.png")?;
        if std::env::var_os("FUZUKUE_SHOT_LONG_CONVERSATION").is_some() {
            self.conversation_baseline(cx).await?;
        }
        let roles = ["front", "light", "heavy", "consult", "bulk"];
        for role in roles {
            self.assert_visible(cx, &format!("chat-model-{role}-model"), false)?;
            self.assert_visible(cx, &format!("chat-model-{role}-reset"), false)?;
        }
        self.click(cx, "title-settings")?;
        for role in roles {
            let model = format!("global-model-{role}-model");
            let effort = format!("global-model-{role}-effort");
            // Model choices load asynchronously and the dialog keeps its scroll
            // position, so wait until each role can be scrolled into view.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while let Err(error) = self.scroll_settings_to(cx, &[&model, &effort]) {
                ensure!(std::time::Instant::now() < deadline, error);
                smol::Timer::after(Duration::from_millis(50)).await;
            }
            self.assert_visible(cx, &model, true)?;
            self.assert_visible(cx, &effort, true)?;
            self.assert_role_fast(cx, "global", role)?;
        }
        self.scroll_settings_to(cx, &["global-model-front-model"])?;
        self.capture(cx, "fuzukue-client-global-models.png")?;
        self.scroll_settings_to(cx, &["global-model-heavy-model"])?;
        self.verify_fixed_fast(cx, None, "heavy").await?;
        self.choose_model_option(cx, "global-model-heavy-fast", 1).await?;
        self.wait_role_model(cx, None, "heavy", "fixture-model", None, false, FastMode::On).await?;
        self.click(cx, "global-model-heavy-model")?;
        self.wait_visible(cx, "global-model-heavy-model-option-2").await?;
        self.capture(cx, "global-model-automatic-menu.png")?;
        self.click(cx, "global-model-heavy-model-option-0")?;
        self.wait_role_model(cx, None, "heavy", "fixture-model", None, true, FastMode::On).await?;
        self.assert_role_fast(cx, "global", "heavy")?;
        self.capture(cx, "global-model-fast.png")?;
        self.choose_model_option(cx, "global-model-heavy-fast", 2).await?;
        self.wait_role_model(cx, None, "heavy", "fixture-model", None, true, FastMode::Automatic).await?;
        self.assert_role_fast(cx, "global", "heavy")?;
        self.capture(cx, "global-model-auto-fast.png")?;
        self.assert_visible(cx, "global-model-heavy-effort", false)?;
        self.assert_visible(cx, "global-model-heavy-base", false)?;
        self.assert_visible(cx, "global-model-heavy-last-auto", false)?;
        self.choose_model_option(cx, "global-model-heavy-model", 2).await?;
        self.wait_role_model(cx, None, "heavy", "fixture-consult", None, false, FastMode::Off).await?;
        self.key(cx, "escape")?;

        self.click(cx, "chat-settings")?;
        self.wait_visible(cx, "chat-model-front-model").await?;
        self.assert_visible(cx, "chat-model-front-reset", false)?;
        self.verify_fixed_fast(cx, Some(&delegated), "front").await?;
        self.reset_chat_front_model(cx).await?;
        self.click(cx, "chat-model-front-model")?;
        self.wait_visible(cx, "chat-model-front-model-option-2").await?;
        self.capture(cx, "chat-model-automatic-menu.png")?;
        self.click(cx, "chat-model-front-model-option-2")?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", None, false, FastMode::Off).await?;
        self.choose_model_option(cx, "chat-model-front-effort", 2).await?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), false, FastMode::Off).await?;
        self.choose_model_option(cx, "chat-model-front-model", 0).await?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), true, FastMode::Off).await?;
        self.assert_visible(cx, "chat-model-front-base", false)?;
        self.assert_visible(cx, "chat-model-front-reset", true)?;
        self.assert_visible(cx, "chat-model-front-effort", false)?;
        self.capture(cx, "chat-model-automatic.png")?;
        self.assert_role_fast(cx, "chat", "front")?;
        self.click(cx, "chat-model-front-fast")?;
        self.wait_visible(cx, "chat-model-front-fast-option-2").await?;
        self.capture(cx, "chat-model-fast-menu.png")?;
        self.click(cx, "chat-model-front-fast-option-1")?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), true, FastMode::On).await?;
        self.capture(cx, "chat-model-fast.png")?;
        self.choose_model_option(cx, "chat-model-front-fast", 0).await?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), true, FastMode::Off).await?;
        self.choose_model_option(cx, "chat-model-front-fast", 2).await?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), true, FastMode::Automatic).await?;
        self.assert_role_fast(cx, "chat", "front")?;
        self.assert_visible(cx, "chat-model-front-reset", true)?;
        self.capture(cx, "chat-model-auto-fast.png")?;
        self.choose_model_option(cx, "chat-model-front-model", 2).await?;
        self.wait_role_model(cx, Some(&delegated), "front", "fixture-consult", Some("high"), false, FastMode::Off).await?;
        for role in ["light", "heavy", "consult", "bulk"] {
            // The chat settings popover scrolls when the window is short.
            self.scroll_area_to(cx, "chat-settings-content", &[&format!("chat-model-{role}-model")])?;
            self.assert_visible(cx, &format!("chat-model-{role}-model"), true)?;
            self.assert_role_fast(cx, "chat", role)?;
            self.assert_visible(cx, &format!("chat-model-{role}-reset"), false)?;
        }
        self.scroll_area_to(cx, "chat-settings-content", &["chat-model-front-model"])?;
        self.capture(cx, "fuzukue-client-chat-settings.png")?;
        self.capture(cx, "dogfood-chat-model.png")?;
        ensure!(matches!(wire::command(address, &Request::GetConversationModel { thread_id: review.clone() }).await?,
            Response::ConversationModel { model: None, .. }));
        self.reset_chat_front_model(cx).await?;
        self.click(cx, "chat-settings")?;
        ensure!(matches!(wire::command(address, &Request::SetConversationModel {
            thread_id: delegated.clone(), model: Some("fixture-consult".into()),
        }).await?, Response::ConversationModel { .. }));
        self.click(cx, "chat-settings")?;
        self.wait_visible(cx, "chat-model-front-model").await?;
        self.click(cx, "permission-mode")?;
        self.capture(cx, "fuzukue-client-permission-mode.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "chat-settings-content", true)?;
        self.click(cx, "chat-settings")?;
        self.assert_visible(cx, "chat-settings-content", false)?;
        self.click(cx, "chat-settings")?;
        self.click(cx, "work-toggle")?;
        self.assert_visible(cx, "chat-settings-content", false)?;
        self.click(cx, "work-close")?;
        self.click(cx, "title-add")?;
        self.click(cx, "new-memo")?;
        self.wait(cx, "new memo opened", |view| view.active_tab
            .and_then(|index| view.tabs[index].memo.as_ref()).is_some()).await?;
        const MEMO: &str = "Release notes\n\nKeep the violet revision for the next review.";
        let memo_id = self.update(cx, |view, _, cx| {
            let tab = &view.tabs[view.active_tab.unwrap()];
            let fuzukue_server_protocol::EditorTabTarget::Memo { memo_id } = &tab.opening.target else {
                unreachable!("opened a memo")
            };
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(MEMO.into()));
            memo_id.clone()
        })?;
        self.key(cx, "ctrl-v")?;
        self.wait(cx, "memo saved to server", |view| view.active_tab
            .and_then(|index| view.tabs[index].memo.as_ref())
            .is_some_and(|memo| memo.saved_text() == MEMO && !memo.saving)).await?;
        ensure!(matches!(wire::command(address, &Request::GetMemo { memo_id }).await?,
            Response::Memo { memo } if memo.text == MEMO));
        self.capture(cx, "dogfood-memo-saved.png")?;
        Ok(())
    }

    async fn verify_attachments(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        use gpui_kit::{point, px, ClipboardItem, ExternalPaths, FileDropEvent, Image, ImageFormat};
        use std::io::Cursor;

        self.wait(cx, "initial thread list", |view| !view.tab_busy && !view.fetching).await?;
        let response = wire::command(address, &Request::CreateThread {
            title: "Attachment preview".into(),
        }).await?;
        let Response::Thread { thread } = response else { return Err(unexpected(response)) };
        let thread = thread.id;
        self.search(cx, "").await?;
        self.wait(cx, "attachment thread in sidebar", |view| view.threads.iter().any(|entry| entry.id == thread)).await?;
        self.find_thread(cx, &thread).await?;
        self.wait(cx, "attachment thread", |view| {
            view.selected.as_ref() == Some(&thread) && view.transcript.is_some()
        }).await?;

        // An oversized file stays in the composer with its failure reason.
        let oversized_dir = tempfile::tempdir()?;
        let oversized = oversized_dir.path().join("oversized.png");
        std::fs::File::create(&oversized)?.set_len(fuzukue_server_protocol::MAX_ATTACHMENT_SIZE + 1)?;
        self.update(cx, |view, _, cx| view.queue_paths(thread.clone(), vec![oversized.clone()], cx))?;
        self.wait(cx, "oversized attachment error", |view| {
            view.drafts[&thread].attachments.pending.first().is_some_and(|file| {
                file.stored.is_none() && file.error.as_deref().is_some_and(|error| error.contains("50 MiB"))
            })
        }).await?;
        ensure!(oversized.exists(), "original file was removed");
        self.capture(cx, "attachments-oversized.png")?;
        let token = self.update(cx, |view, _, _| view.drafts[&thread].attachments.pending[0].token)?;
        self.click(cx, &format!("retry-attachment-{token}"))?;
        self.wait(cx, "oversized attachment retry error", |view| {
            view.drafts[&thread].attachments.pending.first()
                .is_some_and(|file| file.token == token && file.error.is_some())
        }).await?;
        self.click(cx, &format!("detach-{token}"))?;
        ensure!(self.update(cx, |view, _, _| view.drafts[&thread].attachments.pending.is_empty())?,
            "the failed attachment could not be removed");

        let mut png = Cursor::new(Vec::new());
        let image = image::RgbImage::from_fn(785, 1600, |x, y| {
            if (x as i32 - 392).pow(2) + (y as i32 - 800).pow(2) <= 300 * 300 {
                image::Rgb([250, 211, 87])
            } else {
                image::Rgb([46, 84, 158])
            }
        });
        image.write_to(&mut png, image::ImageFormat::Png)?;
        self.update(cx, |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_image(
            &Image::from_bytes(ImageFormat::Png, png.into_inner()),
        )))?;
        self.key(cx, "ctrl-v")?;
        self.wait(cx, "pasted clipboard image", |view| {
            view.drafts[&thread].attachments.pending.first().is_some_and(|file| file.stored.is_some())
        }).await?;
        smol::Timer::after(Duration::from_millis(180)).await;
        self.capture(cx, "attachments-composer.png")?;
        self.update(cx, |view, window, cx| {
            view.drafts[&thread].input.update(cx, |input, cx| {
                input.set_value("画像を確認してね", window, cx);
            });
        })?;
        self.click(cx, "send")?;
        if let Err(error) = self.wait(cx, "image message", |view| {
            view.transcript.as_ref().is_some_and(|transcript| !transcript.active &&
                transcript.lines.iter().any(|line| line.text == "画像を確認してね" && line.attachments.len() == 1)
                && transcript.lines.iter().any(|line| line.text == "Attachments received."))
        }).await {
            let history = wire::command(address, &Request::GetThread { thread_id: thread.clone() }).await;
            return Err(error.context(format!("Fixture server history: {history:?}")));
        }
        self.click(cx, "title-add")?;
        self.click(cx, "new-thread")?;
        self.wait(cx, "another conversation selected", |view| {
            view.selected.as_ref().is_some_and(|selected| selected != &thread)
        }).await?;
        let other = self.update(cx, |view, _, _| view.selected.clone().unwrap())?;
        self.update(cx, |view, _, _| view.attachment_images.clear())?;
        self.find_thread(cx, &thread).await?;
        self.wait(cx, "image materialized from server history on reconnect", |view| {
            view.transcript.as_ref().is_some_and(|transcript| {
                transcript.lines.iter().flat_map(|line| &line.attachments).any(|file| {
                    view.attachment_images.get(&file.id).is_some_and(Option::is_some)
                })
            })
        }).await?;
        smol::Timer::after(Duration::from_millis(180)).await;
        self.update(cx, |view, window, _| {
            let lines = &view.transcript.as_ref().unwrap().lines;
            let (user_index, file) = lines.iter().enumerate().find_map(|(index, line)| {
                line.attachments.first().map(|file| (index, file))
            }).context("Missing image message")?;
            let reply_index = lines.iter().position(|line| line.text == "Attachments received.")
                .context("Missing attachment reply")?;
            let image = window.shot_element_bounds(&format!("message-attachment-image-{}", file.id))
                .context("Missing transcript image bounds")?;
            let user = window.shot_element_bounds(&format!("conversation-row-{user_index}"))
                .context("Missing user row bounds")?;
            let reply = window.shot_element_bounds(&format!("conversation-reply-{reply_index}"))
                .context("Missing reply text bounds")?;
            ensure!(image.size.height > px(0.) && image.size.height <= px(320.));
            ensure!(image.size.width <= px(320.));
            ensure!((image.size.width.as_f32() - image.size.height.as_f32() * 785. / 1600.).abs() <= 1.);
            ensure!(user.size.height <= px(450.), "image message row is too tall: {:?}", user.size);
            ensure!(image.left() >= user.left() && image.right() <= user.right());
            ensure!(image.bottom() <= user.bottom() && user.bottom() <= reply.top());
            ensure!(reply.left() >= user.left() && reply.right() <= user.right());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "attachments-transcript.png")?;
        self.verify_chat_model_flow(&thread, &other, cx).await?;

        let dir = tempfile::tempdir()?;
        let file = dir.path().join("synthetic-notes.txt");
        std::fs::write(&file, b"Synthetic attachment fixture\n")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = point(px(500.), px(300.));
            let paths = ExternalPaths([file].into_iter().collect());
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Entered { position, paths }), cx);
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Pending { position }), cx);
            window.dispatch_event(PlatformInput::FileDrop(FileDropEvent::Submit { position }), cx);
        })?;
        self.wait(cx, "dropped file upload", |view| {
            view.drafts[&thread].attachments.pending.first()
                .and_then(|file| file.stored.as_ref())
                .is_some_and(|file| file.name == "synthetic-notes.txt")
        }).await?;
        self.click_view_item(cx, "inbox")?;
        self.wait(cx, "inbox with both uploads", |view| view.drafts[&thread].attachments.inbox.len() == 2).await?;
        self.capture(cx, "attachments-inbox.png")?;
        let file = self.update(cx, |view, _, _| view.drafts[&thread].attachments.inbox[0].id.clone())?;
        self.click(cx, &format!("remove-{file}"))?;
        self.wait(cx, "inbox removal", |view| view.drafts[&thread].attachments.inbox.len() == 1).await?;

        // The resident fixture echoes text, so both clipboard formats can be checked.
        const CODE: &str = "fn main() {}";
        const MARKDOWN: &str = "Example\n\n```rust\nfn main() {}\n```";
        self.click_view_item(cx, "inbox")?;
        let request = Request::PostMessage {
            thread_id: thread.clone(),
            client_request_id: "copy-fixture".into(),
            queue_if_busy: false,
            text: MARKDOWN.into(),
            attachment_ids: Vec::new(),
        };
        ensure!(matches!(wire::command(address, &request).await?, Response::Accepted { .. }));
        self.wait(cx, "reply with code", |view| {
            view.transcript.as_ref().is_some_and(|transcript| {
                !transcript.active && transcript.lines.iter()
                    .any(|line| line.role == Role::Reply && line.text == MARKDOWN)
            })
        }).await?;
        let reply_index = self.update(cx, |view, _, _| {
            view.transcript.as_ref().unwrap().lines.iter()
                .position(|line| line.role == Role::Reply && line.text == MARKDOWN).unwrap()
        })?;
        self.click(cx, &format!("copy-reply-{reply_index}"))?;
        let clipboard = |cx: &mut AsyncApp| {
            self.update(cx, |_, _, cx| cx.read_from_clipboard().and_then(|item| item.text()))
        };
        ensure!(clipboard(cx)?.as_deref() == Some(MARKDOWN), "Reply copy changed the Markdown");
        self.click(cx, "copy-code")?;
        ensure!(clipboard(cx)?.as_deref().map(str::trim_end) == Some(CODE), "Code copy included the fence");
        self.capture(cx, "chat-copy.png")?;

        let source = oversized_dir.path().join("large-screen.png");
        image.save(&source)?;
        let original_len = fuzukue_server_protocol::MAX_ATTACHMENT_SIZE + 1024;
        std::fs::OpenOptions::new().write(true).open(&source)?.set_len(original_len)?;
        self.update(cx, |view, _, cx| view.queue_paths(thread.clone(), vec![source.clone()], cx))?;
        self.wait(cx, "large PNG exceeds the original upload limit", |view| {
            view.drafts[&thread].attachments.pending.last()
                .is_some_and(|file| file.error.as_deref().is_some_and(|error| error.contains("50 MiB")))
        }).await?;
        let token = self.update(cx, |view, _, _| view.drafts[&thread].attachments.pending.last().unwrap().token)?;
        self.click(cx, &format!("reduce-attachment-{token}"))?;
        self.wait(cx, "reduced PNG attached", |view| {
            view.drafts[&thread].attachments.pending.last()
                .and_then(|file| file.ready_attachment())
                .is_some_and(|file| file.name == "large-screen-reduced.png"
                    && file.media_type == "image/png"
                    && file.size <= fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT)
        }).await?;
        ensure!(std::fs::metadata(&source)?.len() == original_len, "Image reduction modified the source");
        smol::Timer::after(Duration::from_millis(180)).await;
        self.capture(cx, "attachments-reduced.png")?;
        Ok(())
    }

    fn assert_role_fast(&self, cx: &mut AsyncApp, scope: &str, role: &str) -> Result<()> {
        let id = format!("{scope}-model-{role}");
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let label = window.shot_element_bounds(&format!("{id}-label"))
                .with_context(|| format!("Missing {id} role label"))?;
            let fast = window.shot_element_bounds(&format!("{id}-fast"))
                .with_context(|| format!("Missing {id} Fast control"))?;
            let gap = fast.left() - label.right();
            ensure!(
                (gap - crate::sizes::TARGET_GAP).abs() <= px(2.)
                    && (label.center().y - fast.center().y).abs() <= px(1.),
                "{id} Fast must sit immediately beside its role label: {label:?}, {fast:?}"
            );
            if let Some(reset) = window.shot_element_bounds(&format!("{id}-reset")) {
                ensure!(fast.right() <= reset.left() || fast.bottom() <= reset.top(),
                    "{id} Fast and reset must not overlap: {fast:?}, {reset:?}");
            }
            Ok(())
        })?
    }

    async fn verify_fixed_fast(&self, cx: &mut AsyncApp, thread: Option<&str>, role: &str) -> Result<()> {
        let scope = if thread.is_some() { "chat" } else { "global" };
        let field = format!("{scope}-model-{role}-fast");
        let address = self.update(cx, |view, _, _| view.address)?;
        let request = Request::GetRoleModelSettings { thread_id: thread.map(str::to_owned), discover: false };
        let settings = || async {
            match wire::command(address, &request).await? {
                Response::RoleModelSettings { defaults, overrides, .. } => Ok((defaults, overrides)),
                response => Err(unexpected(response)),
            }
        };
        let before = settings().await?;
        self.assert_role_fast(cx, scope, role)?;
        self.click(cx, &field)?;
        let automatic = format!("{field}-option-2");
        self.wait_visible(cx, &automatic).await?;
        self.capture(cx, &format!("{scope}-model-fixed-fast-menu.png"))?;
        self.click(cx, &automatic)?;
        // A disabled item neither dismisses the popup nor pins an inherited setting.
        ensure!(settings().await? == before, "{field} accepted automatic speed for a fixed model");
        self.assert_visible(cx, &automatic, true)?;
        self.click(cx, &format!("{field}-option-1"))?;
        self.wait_role_model(cx, thread, role, "fixture-model", None, false, FastMode::On).await?;
        self.choose_model_option(cx, &field, 0).await?;
        self.wait_role_model(cx, thread, role, "fixture-model", None, false, FastMode::Off).await
    }

    async fn reset_chat_front_model(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "chat-model-front-reset")?;
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let visible = cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                window.shot_element_bounds("chat-model-front-reset").is_some()
            })?;
            if !visible { return Ok(()); }
            ensure!(Instant::now() < until, "The inherited role still shows override controls");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    async fn choose_model_option(&self, cx: &mut AsyncApp, field: &str, index: usize) -> Result<()> {
        self.click(cx, field)?;
        let option = format!("{field}-option-{index}");
        self.wait_visible(cx, &option).await?;
        self.click(cx, &option)
    }

    async fn wait_role_model(
        &self, cx: &mut AsyncApp, thread: Option<&str>, role: &str, model: &str, effort: Option<&str>,
        automatic: bool, speed: FastMode,
    ) -> Result<()> {
        let address = self.update(cx, |view, _, _| view.address)?;
        let request = Request::GetRoleModelSettings { thread_id: thread.map(str::to_owned), discover: false };
        let start = Instant::now();
        loop {
            let response = wire::command(address, &request).await?;
            let response = serde_json::to_value(response)?;
            let scope = if thread.is_some() { "overrides" } else { "defaults" };
            let choice = &response[scope][role];
            if choice["model"] == model && choice["effort"].as_str() == effort
                && choice["automatic"].as_bool().unwrap_or(false) == automatic
                && choice["fast"].as_bool().unwrap_or(false) == (speed == FastMode::On)
                && choice["auto_fast"].as_bool().unwrap_or(false) == (speed == FastMode::Automatic) {
                // Let the settings pane consume the response before opening its next field.
                smol::Timer::after(Duration::from_millis(50)).await;
                return Ok(());
            }
            ensure!(start.elapsed() < Duration::from_secs(12), "Waiting for {scope}/{role}: {response}");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    async fn verify_chat_model_flow(&self, thread: &str, other: &str, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::{ConversationBackend, ModelRole};
        self.click(cx, "chat-settings")?;
        self.wait_visible(cx, "chat-model-front-model").await?;
        // The automatic option is available before the model catalog arrives.
        let deadline = Instant::now() + Duration::from_secs(12);
        while self.update(cx, |view, _, cx| view.chat_role_models.as_ref().unwrap().read(cx).discovering)? {
            ensure!(Instant::now() < deadline, "Waiting for the model catalog");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        self.choose_model_option(cx, "chat-model-front-model", 5).await?;
        self.wait_role_model(cx, Some(thread), "front", "fixture-sonnet", Some("low"), false, FastMode::Off).await?;
        self.choose_model_option(cx, "chat-model-front-effort", 2).await?;
        self.wait_role_model(cx, Some(thread), "front", "fixture-sonnet", Some("high"), false, FastMode::Off).await?;
        self.capture(cx, "chat-model-picker.png")?;
        self.click(cx, "chat-settings")?;

        let address = self.update(cx, |view, _, _| view.address)?;
        self.find_thread(cx, other).await?;
        self.wait(cx, "the other conversation opened", |view| {
            view.selected.as_deref() == Some(other) && !view.sidebar_search.visible && !view.tab_busy
        }).await?;
        let response = wire::command(address, &Request::GetRoleModelSettings {
            thread_id: Some(other.into()), discover: false,
        }).await?;
        ensure!(matches!(response, Response::RoleModelSettings { overrides, defaults, .. }
            if overrides.is_empty() && defaults[&ModelRole::Front].model == "fixture-front"));
        self.find_thread(cx, thread).await?;
        self.wait(cx, "the restored Claude selection applies its image limit", |view| {
            view.selected.as_deref() == Some(thread) && !view.sidebar_search.visible && !view.tab_busy
                && view.chat_image_limit.is_some()
                && view.transcript.as_ref().is_some_and(|transcript| !transcript.active)
        }).await?;
        self.update(cx, |view, window, cx| {
            view.drafts[thread].input.update(cx, |input, cx| {
                input.set_value("Report fixture model", window, cx);
            });
        })?;
        self.click(cx, "send")?;
        self.wait(cx, "Claude responded to the next turn", |view| {
            view.transcript.as_ref().is_some_and(|transcript| {
                !transcript.active && transcript.lines.last().is_some_and(|line| {
                    line.role == Role::Reply && line.text == "Claude native reply"
                })
            })
        }).await?;
        let response = wire::command(address, &Request::GetConversationModelSettings {
            thread_id: thread.into(), discover: false,
        }).await?;
        ensure!(matches!(response, Response::ConversationModelSettings { last_used: Some(model), .. }
            if model.backend == Some(ConversationBackend::Claude) && model.model == "fixture-sonnet-actual"));
        self.capture(cx, "chat-model-used.png")?;

        self.click(cx, "chat-settings")?;
        self.wait_visible(cx, "chat-model-front-model").await?;
        self.click(cx, "chat-model-front-reset")?;
        self.wait(cx, "the inherited Codex model restores the image limit", |view| {
            view.chat_image_limit.is_none() && view.chat_image_limit_task.is_none()
        }).await?;
        self.click(cx, "chat-settings")?;
        Ok(())
    }

    fn update<R>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Client, &mut Window, &mut Context<Client>) -> R,
    ) -> Result<R> {
        cx.update_window(self.handle, |_, window, cx| {
            self.view.update(cx, |view, cx| f(view, window, cx))
        })
    }

    async fn wait(
        &self,
        cx: &mut AsyncApp,
        description: &str,
        ready: impl Fn(&Client) -> bool,
    ) -> Result<()> {
        let start = Instant::now();
        loop {
            let (ready, error) = self.update(cx, |view, _, _| {
                (
                    ready(view),
                    view.stream_error
                        .as_ref()
                        .or(view.list_error.as_ref())
                        .cloned(),
                )
            })?;
            if ready {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Waiting for {description}: {error:?}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    async fn conversation_baseline(&self, cx: &mut AsyncApp) -> Result<()> {
        use fuzukue_server_protocol::{Event, EventBody};

        const ROWS: usize = 5_000;
        const FRAMES: usize = 9;
        let (saved_transcript, saved_scroll) = self.update(cx, |view, _, cx| {
            let mut transcript = super::Transcript::default();
            for pair in 0..ROWS / 2 {
                transcript.apply(Event {
                    cursor: (pair * 2 + 1) as u64,
                    body: EventBody::UserMessage {
                        client_request_id: format!("message-{pair}"),
                        text: format!("Review heading {pair} and the related notes."),
                        attachments: Vec::new(),
                        regenerates: None,
                        steering: None,
                    },
                });
                transcript.apply(Event {
                    cursor: (pair * 2 + 2) as u64,
                    body: EventBody::ReplyDelta {
                        text: format!("### Review {pair}\n\n{}", "Paragraph with **details**.\n\n".repeat(pair % 5 + 1)),
                        document_edit: None,
                    },
                });
            }
            let saved = view.transcript.replace(transcript);
            let scroll = std::mem::replace(&mut view.scroll,
                gpui_kit::ListState::new(ROWS, gpui_kit::ListAlignment::Top, px(160.))
                    .with_uniform_item_height(px(72.)));
            view.scroll.set_follow_mode(gpui_kit::FollowMode::Tail);
            cx.notify();
            (saved, scroll)
        })?;
        let mut times = Vec::with_capacity(FRAMES);
        let initial_height = cx.update_window(self.handle, |_, window, cx| {
            let start = Instant::now();
            window.draw(cx).clear(cx);
            eprintln!("conversation {ROWS} rows, initial draw: {:?}", start.elapsed());
            let initial_height = self.view.read(cx).scroll.bounds_for_item(ROWS - 1)
                .context("Missing the original tail row")?.size.height;
            for frame in 0..FRAMES {
                let start = Instant::now();
                self.view.update(cx, |view, cx| {
                    let cursor = view.transcript.as_ref().unwrap().cursor + 1;
                    let event = Event {
                        cursor,
                        body: EventBody::ReplyDelta {
                            text: format!("\n\nStreaming paragraph {frame}."),
                            document_edit: None,
                        },
                    };
                    view.apply_transcript_event(event);
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                times.push(start.elapsed());
            }
            Ok::<_, anyhow::Error>(initial_height)
        })??;
        times.sort_unstable();
        eprintln!("conversation {ROWS} rows, {FRAMES} streamed paragraphs median update and draw: {:?}", times[FRAMES / 2]);
        cx.update_window(self.handle, |_, window, cx| {
            ensure!(window.shot_element_bounds("conversation-row-4999").is_some());
            ensure!(window.shot_element_bounds("conversation-row-0").is_none());
            let stats = self.view.read(cx).scroll.frame_stats();
            eprintln!("conversation rows laid out: {}, painted: {}", stats.laid_out, stats.painted);
            ensure!(stats.laid_out > 0 && stats.laid_out <= 48);
            Ok::<_, anyhow::Error>(())
        })??;
        // The Markdown parser commits asynchronously. Check the visible tail after
        // the streamed paragraphs have increased its measured height.
        let start = Instant::now();
        loop {
            let settled = cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                let scroll = &self.view.read(cx).scroll;
                scroll.bounds_for_item(ROWS - 1).is_some_and(|row| {
                    let difference = row.bottom() - scroll.viewport_bounds().bottom();
                    row.size.height >= initial_height + px(150.)
                        && difference.abs() <= px(1.)
                })
            })?;
            if settled {
                break;
            }
            ensure!(start.elapsed() < Duration::from_secs(5),
                "The list did not follow the last reply as the streamed Markdown increased its height");
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        self.capture(cx, "conversation-5000-tail.png")?;
        let anchor = gpui_kit::ListOffset { item_ix: 2500, offset_in_item: px(0.) };
        self.update(cx, |view, _, cx| {
            view.scroll.pause_following_tail();
            view.scroll.scroll_to(anchor);
            cx.notify();
        })?;
        self.capture(cx, "conversation-5000-earlier.png")?;
        self.update(cx, |view, _, cx| {
            let cursor = view.transcript.as_ref().unwrap().cursor + 1;
            view.apply_transcript_event(Event {
                cursor,
                body: EventBody::UserMessage {
                    client_request_id: "new-tail-message".into(),
                    text: "A new message at the end.".into(),
                    attachments: Vec::new(),
                    regenerates: None,
                    steering: None,
                },
            });
            cx.notify();
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(self.view.read(cx).scroll.logical_scroll_top() == anchor);
            ensure!(window.shot_element_bounds("conversation-row-2500").is_some());
            ensure!(window.shot_element_bounds("conversation-row-5000").is_none());
            Ok::<_, anyhow::Error>(())
        })??;
        self.update(cx, |view, _, cx| {
            view.scroll.set_follow_mode(gpui_kit::FollowMode::Tail);
            cx.notify();
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("conversation-row-5000").is_some());
            Ok::<_, anyhow::Error>(())
        })??;
        self.update(cx, |view, _, cx| {
            view.transcript = saved_transcript;
            view.scroll = saved_scroll;
            cx.notify();
        })?;
        Ok(())
    }

    async fn history_baseline(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click_view_item(cx, "history-toggle")?;
        self.wait(cx, "Git history response", |view| view.history.git.item_count() == 128).await?;
        self.capture(cx, "dogfood-history-latest.png")?;
        cx.update_window(self.handle, |_, window, cx| {
            let position = window.shot_element_bounds("git-history-list").unwrap().center();
            window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                position,
                // Scroll past the full first page even when the viewport is small.
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-10000.))),
                ..Default::default()
            }), cx);
        })?;
        self.wait(cx, "next Git history page", |view| view.history.git.item_count() == 256).await?;
        self.click_view_item(cx, "history-toggle")?;
        Ok(())
    }

    async fn verify_references(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        let roots = super::document_browser::legacy_document_roots(address).await?;
        let root = roots.first().context("Missing reference fixture root")?;
        let entries = super::document_browser::list_folder(address, &root.toryo_id, "").await?;
        let visible: Vec<_> = entries.iter().filter_map(|entry| entry.document_id.as_ref()).collect();
        ensure!(visible.len() == 3, "Expected three current files, got {entries:?}");

        let mut historical = Vec::new();
        for entry in entries.iter().filter(|entry| entry.document_id.is_some()) {
            let response = wire::command(address, &Request::RegisterDocument {
                locator: fuzukue_server_protocol::DocumentLocator {
                    toryo_id: root.toryo_id.clone(),
                    root_id: "previous-root".into(),
                    relative_path: entry.name.clone(),
                },
                display_name: entry.name.clone(),
                origin_thread_id: None,
            }).await?;
            let Response::Document { document } = response else { return Err(unexpected(response)) };
            historical.push(document.id);
        }

        self.click_view_item(cx, "reference-toggle")?;
        self.wait(cx, "references roots and documents loaded", |view| {
            view.reference_roots.as_ref().is_some_and(Result::is_ok)
                && !view.sidebar_search.loading
                && historical.iter().all(|id| view.sidebar_search.documents.iter().any(|doc| &doc.id == id))
        }).await?;
        self.assert_visible(cx, "reference-materials", true)?;
        self.assert_visible(cx, "work-pane", false)?;
        for id in visible {
            self.assert_visible(cx, &format!("reference-{id}"), true)?;
        }
        for id in historical {
            self.assert_visible(cx, &format!("reference-{id}"), false)?;
        }
        self.capture(cx, "fuzukue-client-references.png")?;
        Ok(())
    }

    /// Scrolls the global settings dialog from the top until every id is fully visible.
    fn scroll_settings_to(&self, cx: &mut AsyncApp, ids: &[&str]) -> Result<()> {
        self.scroll_area_to(cx, "global-settings-content", ids)
    }

    /// Scrolls a scroll area from the top until every id is fully visible.
    fn scroll_area_to(&self, cx: &mut AsyncApp, area_id: &str, ids: &[&str]) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            window.draw(cx).clear(cx);
            let area = window
                .shot_element_bounds(area_id)
                .with_context(|| format!("Missing scroll area {area_id}"))?;
            let position = area.center();
            let scroll = |window: &mut Window, cx: &mut gpui_kit::App, delta: f32| {
                window.dispatch_event(PlatformInput::Scroll(gpui_kit::ScrollEvent {
                    position,
                    delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(delta))),
                    ..Default::default()
                }), cx);
                window.draw(cx).clear(cx);
            };
            scroll(window, cx, 10000.);
            for _ in 0..40 {
                if ids.iter().all(|id| window.shot_element_bounds(id).is_some_and(|bounds| {
                    bounds.size.height >= crate::sizes::TOUCH_TARGET
                        && bounds.top() >= area.top()
                        && bounds.bottom() <= area.bottom()
                })) {
                    return Ok(());
                }
                scroll(window, cx, -60.);
            }
            bail!("Could not scroll {area_id} to {ids:?}: area {area:?}, found {:?}", ids.iter().map(|id| window.shot_element_bounds(id)).collect::<Vec<_>>())
        })?
    }

    async fn wait_visible(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match self.assert_visible(cx, id, true) {
                Ok(()) => return Ok(()),
                Err(error) if std::time::Instant::now() >= deadline => return Err(error),
                Err(_) => smol::Timer::after(Duration::from_millis(20)).await,
            };
        }
    }

    fn assert_visible(&self, cx: &mut AsyncApp, id: &str, visible: bool) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            // Anchored popups measure their trigger on the first frame and
            // paint their content on the next one.
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds(id).is_some() == visible,
                "Unexpected visibility for {id}, expected {visible}");
            Ok(())
        })?
    }

    fn click_view_item(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-view")?;
        self.click(cx, id)
    }

    fn click(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        click(cx, self.handle, id)
    }

    fn tap(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        use gpui_kit::{TouchEvent, TouchId, TouchPhase};

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds(id)
                .with_context(|| format!("Missing touch target {id}"))?.center();
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                window.dispatch_event(PlatformInput::Touch(TouchEvent {
                    id: TouchId(1),
                    phase,
                    position,
                    predicted_position: None,
                    force: None,
                }), cx);
            }
            Ok(())
        })?
    }

    fn hover(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds(id)
                .with_context(|| format!("Missing hover target {id}"))?.center();
            window.dispatch_event(PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position, ..Default::default()
            }), cx);
            Ok(())
        })?
    }

    fn key(&self, cx: &mut AsyncApp, key: &str) -> Result<()> {
        let stroke = Keystroke::parse_with_os(key, OperatingSystem::Linux)
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(stroke, cx);
        })
    }

    fn capture(&self, cx: &mut AsyncApp, file: &str) -> Result<()> {
        capture(cx, self.handle, &self.output.join(file))
    }
}

fn check_chat_status_layout(window: &Window, active: bool) -> Result<()> {
    let row = window.shot_element_bounds("chat-status-row").context("Missing chat status row")?;
    let toggle = window.shot_element_bounds("work-toggle").context("Missing work toggle")?;
    let context = window.shot_element_bounds("chat-status-context").context("Missing context status")?;
    let settings = window.shot_element_bounds("chat-settings").context("Missing chat settings")?;
    let input = window.shot_element_bounds("chat-input-box").context("Missing composer input")?;
    let composer = window.shot_element_bounds("chat-composer").context("Missing composer")?;
    ensure!(row.size.height == px(44.), "Status strip must be 44 px tall");
    for (name, target) in [("work toggle", toggle), ("context", context), ("chat settings", settings)] {
        ensure!(target.size.height >= px(44.) && target.size.width >= px(44.), "{name} must have a 44 px target");
        ensure!(target.top() >= row.top() && target.bottom() <= row.bottom(), "{name} must fit in the strip");
    }
    ensure!(context.left() == toggle.right() && context.right() == settings.left(),
        "Status items must touch without gaps or overlaps");
    ensure!(settings.right() == row.right(), "Status items must reach the edge of the strip");
    ensure!(row.bottom() == input.top(), "Status strip must sit directly above the composer input");
    ensure!(composer.bottom() - input.bottom() <= px(8.), "No status row may be rendered below the composer input");
    if active {
        let thinking = window.shot_element_bounds("chat-status").context("Missing activity indicator")?;
        ensure!(thinking.left() >= row.left() && thinking.right() <= toggle.left(), "Activity and status items must not overlap");
        ensure!(thinking.top() >= row.top() && thinking.bottom() <= row.bottom(), "Activity must fit in the strip");
    } else {
        ensure!(window.shot_element_bounds("chat-status").is_none(), "Idle strip must not show activity");
    }
    Ok(())
}

pub(super) fn click(cx: &mut AsyncApp, handle: AnyWindowHandle, id: &str) -> Result<()> {
    cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        let position = window.shot_element_bounds(id)
            .with_context(|| format!("Missing button {id}"))?.center();
        click_at(window, cx, position);
        Ok(())
    })?
}

pub(super) fn click_at(window: &mut Window, cx: &mut gpui_kit::App, position: gpui_kit::Point<gpui_kit::Pixels>) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            position, click_count: 1, ..Default::default()
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            position, click_count: 1, ..Default::default()
        }),
        cx,
    );
}

pub(super) fn capture(cx: &mut AsyncApp, handle: AnyWindowHandle, target: &std::path::Path) -> Result<()> {
    let xid = cx.update_window(handle, |_, window, cx| {
        window.draw(cx).clear(cx);
        window.present_if_needed();
        match window.window_handle()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Ok(u64::from(handle.window.get())),
            RawWindowHandle::Xlib(handle) => Ok(handle.window as u64),
            _ => bail!("Expected an X11 window"),
        }
    })??;
    let status = Command::new("import")
        .args(["-window", &format!("0x{xid:x}")])
        .arg(target)
        .status()
        .context("Running ImageMagick import")?;
    ensure!(status.success(), "Failed to capture {}", target.display());
    println!("{}", target.display());
    Ok(())
}

fn rows_match(view: &Client, id: &str, expected: &[(Role, &str)]) -> bool {
    view.selected.as_deref() == Some(id)
        && view.transcript.as_ref().is_some_and(|t| {
            t.lines
                .iter()
                .filter(|line| matches!(line.role, Role::User | Role::Reply))
                .map(|line| (line.role, line.text.as_str()))
                .eq(expected.iter().copied())
        })
}

async fn seed(address: SocketAddr, title: &str, text: &str) -> Result<String> {
    let request = Request::CreateThread {
        title: title.into(),
    };
    let id = match wire::command(address, &request).await? {
        Response::Thread { thread } => thread.id,
        response => return Err(unexpected(response)),
    };
    let request = Request::PostMessage {
        thread_id: id.clone(),
        client_request_id: "seed".into(),
        queue_if_busy: false,
        text: text.into(),
        attachment_ids: Vec::new(),
    };
    match wire::command(address, &request).await? {
        Response::Accepted { thread_id, .. } if thread_id == id => Ok(id),
        response => Err(unexpected(response)),
    }
}

async fn posted_messages(address: SocketAddr, id: &str) -> Result<Vec<String>> {
    let request = Request::GetThread {
        thread_id: id.into(),
    };
    match wire::command(address, &request).await? {
        Response::Thread { thread } if thread.id == id => Ok(thread
            .events
            .into_iter()
            .filter_map(|event| match event.body {
                EventBody::UserMessage { text, .. } => Some(text),
                _ => None,
            })
            .collect()),
        response => Err(unexpected(response)),
    }
}
