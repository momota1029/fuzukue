//! Editor tabs across server restarts. The harness owns its fixture servers, so it can
//! stop them while windows stay open, and gives every window its own connection.

use std::{
    fs,
    io::{BufRead as _, Write as _},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentLocator, EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{AsyncApp, ClipboardItem};
use serde::{Deserialize, Serialize};
use smol::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};

use super::{
    rows_match, seed,
    tabs::{create_memo, open_tabs},
    Role, Runner,
};
use crate::{unexpected, wire};

/// Directory that holds the built `fuzukue-server`, `toryo-server`, and `toryo`.
pub(super) const BINARIES: &str = "FUZUKUE_SHOT_RESTART_BIN";
/// Scratch directory for server state. Setting it selects this scenario.
pub(super) const SCRATCH: &str = "FUZUKUE_SHOT_RESTART_RUN";
/// Set for the new client process that checks what was saved.
pub(super) const SAVED: &str = "FUZUKUE_SHOT_RESTART_SAVED";

const AGE: &str = "\
import sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute('UPDATE editor_tabs SET last_used_at = unixepoch() - 8 * 86400 WHERE closed_sequence IS NULL')
";

const PROTECTION: &str = "\
import json, sqlite3, sys
with sqlite3.connect(sys.argv[1]) as db:
    print(json.dumps(db.execute('''
        SELECT coalesce(t.memo_id, t.document_id, t.thread_id), max(p.draft), max(p.pending_save)
        FROM editor_tab_protection p JOIN editor_tabs t
            ON t.position = p.tab_position AND t.generation = p.generation
        WHERE t.closed_sequence IS NULL GROUP BY 1 ORDER BY 1''').fetchall()))
";

#[derive(Serialize, Deserialize)]
pub(super) struct Saved {
    pinned: EditorTab,
    memos: Vec<(EditorTab, String)>,
    documents: Vec<(EditorTab, String, String)>,
    conversation: (EditorTab, String),
}

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start a server and read the address from its `listening on` line.
async fn start_server(command: &mut Command, log: &Path) -> Result<(Process, SocketAddr)> {
    let output = fs::File::create(log)?;
    let process = Process(command.stdout(Stdio::null()).stderr(output).spawn()?);
    let start = Instant::now();
    loop {
        let text = fs::read_to_string(log)?;
        let address = text
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .find_map(|line| line.split_once("listening on "))
            .map(|(_, rest)| rest.split([';', '\n']).next().unwrap_or_default().trim());
        if let Some(address) = address {
            return Ok((process, address.parse()?));
        }
        ensure!(
            start.elapsed() < Duration::from_secs(20),
            "Server did not start: {text}"
        );
        smol::Timer::after(Duration::from_millis(20)).await;
    }
}

/// One window's connection. Odd epochs are disconnected.
struct Link {
    address: SocketAddr,
    epoch: Arc<AtomicUsize>,
    hold_saves: Arc<AtomicBool>,
    _task: smol::Task<()>,
}

impl Link {
    async fn open(upstream: Arc<Mutex<SocketAddr>>) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let epoch = Arc::new(AtomicUsize::new(0));
        let hold_saves = Arc::new(AtomicBool::new(false));
        let current = epoch.clone();
        let hold = hold_saves.clone();
        let task = smol::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let opened = current.load(Ordering::SeqCst);
                if opened % 2 != 0 {
                    continue;
                }
                let server = *upstream.lock().unwrap();
                let current = current.clone();
                let hold = hold.clone();
                smol::spawn(async move {
                    let Ok(server) = TcpStream::connect(server).await else {
                        return;
                    };
                    let replies = smol::io::copy(server.clone(), client.clone());
                    smol::future::race(
                        smol::future::race(
                            async {
                                forward(client, server, &hold).await.ok();
                            },
                            async {
                                replies.await.ok();
                            },
                        ),
                        async {
                            while current.load(Ordering::SeqCst) == opened {
                                smol::Timer::after(Duration::from_millis(10)).await;
                            }
                        },
                    )
                    .await;
                })
                .detach();
            }
        });
        Ok(Self {
            address,
            epoch,
            hold_saves,
            _task: task,
        })
    }

    fn disconnect(&self) {
        if self.epoch.load(Ordering::SeqCst) % 2 == 0 {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn connect(&self) {
        if self.epoch.load(Ordering::SeqCst) % 2 != 0 {
            self.epoch.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn forward(client: TcpStream, mut server: TcpStream, hold: &AtomicBool) -> Result<()> {
    let mut requests = BufReader::new(client);
    let mut line = String::new();
    while requests.read_line(&mut line).await? != 0 {
        if hold.load(Ordering::SeqCst)
            && matches!(serde_json::from_str(&line), Ok(Request::SaveMemo { .. }))
        {
            while hold.load(Ordering::SeqCst) {
                smol::Timer::after(Duration::from_millis(10)).await;
            }
            // The client has given up on this attempt. Its retry carries the save.
            return Ok(());
        }
        server.write_all(line.as_bytes()).await?;
        line.clear();
    }
    Ok(())
}

fn python(script: &str, database: &Path) -> Result<String> {
    let output = Command::new("python3")
        .args(["-I", "-c", script])
        .arg(database)
        .output()?;
    ensure!(
        output.status.success(),
        "Fixture database script failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn git_init(root: &Path) -> Result<()> {
    let status = Command::new("git")
        .args(["init", "--quiet", "--template="])
        .arg(root)
        .status()?;
    ensure!(status.success(), "git init failed");
    Ok(())
}

/// A harness request, with the request in the error when the server stalls.
async fn send_request(address: SocketAddr, request: &Request) -> Result<Response> {
    let start = Instant::now();
    wire::command(address, request)
        .await
        .with_context(|| format!("{request:?} failed after {:?}", start.elapsed()))
}

async fn expect_tab(address: SocketAddr, request: Request) -> Result<EditorTab> {
    match send_request(address, &request).await? {
        Response::EditorTabChanged { tab: Some(tab) } => Ok(tab),
        response => Err(unexpected(response)),
    }
}

async fn open_target(address: SocketAddr, target: EditorTabTarget, key: &str) -> Result<EditorTab> {
    expect_tab(
        address,
        Request::OpenEditorTab {
            target,
            client_request_id: key.into(),
        },
    )
    .await
}

async fn memo_text(address: SocketAddr, tab: &EditorTab) -> Result<(String, i64)> {
    let EditorTabTarget::Memo { memo_id } = &tab.target else {
        bail!("Expected a memo")
    };
    match send_request(
        address,
        &Request::GetMemo {
            memo_id: memo_id.clone(),
        },
    )
    .await?
    {
        Response::Memo { memo } => Ok((memo.text, memo.revision)),
        response => Err(unexpected(response)),
    }
}

async fn save_memo(address: SocketAddr, tab: &EditorTab, text: &str) -> Result<()> {
    let (_, expected_revision) = memo_text(address, tab).await?;
    let request = Request::SaveMemo {
        tab: tab.clone(),
        expected_revision,
        text: text.into(),
    };
    match send_request(address, &request).await? {
        Response::Memo { .. } => Ok(()),
        response => Err(unexpected(response)),
    }
}

pub(super) async fn new_memo(address: SocketAddr, key: &str, text: &str) -> Result<EditorTab> {
    let tab = create_memo(address, key)
        .await
        .with_context(|| format!("Creating memo {key}"))?;
    save_memo(address, &tab, text).await?;
    Ok(tab)
}

async fn check_recent(address: SocketAddr, expected: &[&str]) -> Result<()> {
    let Response::Documents { documents } =
        send_request(address, &Request::ListRecentDocuments).await?
    else {
        anyhow::bail!("Missing recent documents after restart")
    };
    let recent: Vec<_> = documents.iter().map(|doc| doc.locator.relative_path.as_str()).collect();
    ensure!(recent == expected, "Unexpected history {recent:?}");
    Ok(())
}

async fn new_document(
    address: SocketAddr,
    toryo_id: &str,
    root_id: &str,
    name: &str,
) -> Result<EditorTab> {
    let request = Request::RegisterDocument {
        locator: DocumentLocator {
            toryo_id: toryo_id.into(),
            root_id: root_id.into(),
            relative_path: name.into(),
        },
        display_name: name.into(),
        origin_thread_id: None,
    };
    let document_id = match send_request(address, &request).await? {
        Response::Document { document } => document.id,
        response => return Err(unexpected(response)),
    };
    open_target(address, EditorTabTarget::Document { document_id }, name).await
}

fn target_id(tab: &EditorTab) -> &str {
    match &tab.target {
        EditorTabTarget::Conversation { thread_id } => thread_id,
        EditorTabTarget::Document { document_id } => document_id,
        EditorTabTarget::Memo { memo_id } => memo_id,
    }
}

fn ids<'a>(tabs: impl IntoIterator<Item = &'a EditorTab>) -> Vec<String> {
    let mut ids: Vec<_> = tabs
        .into_iter()
        .map(|tab| target_id(tab).to_owned())
        .collect();
    ids.sort();
    ids
}

/// Wait until the server's open set is exactly `expected`, with no duplicate identity.
async fn wait_open(address: SocketAddr, expected: &[&EditorTab], description: &str) -> Result<()> {
    let expected = ids(expected.iter().copied());
    let start = Instant::now();
    loop {
        let open = ids(&open_tabs(address).await.context(description.to_owned())?);
        if open == expected {
            println!("{description}: {} open", open.len());
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Waiting for {description}: expected {expected:?}, got {open:?}"
        );
        smol::Timer::after(Duration::from_millis(50)).await;
    }
}

async fn wait_file(path: &Path, expected: &str) -> Result<()> {
    let start = Instant::now();
    while fs::read_to_string(path)? != expected {
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Waiting for {}",
            path.display()
        );
        smol::Timer::after(Duration::from_millis(30)).await;
    }
    Ok(())
}

impl Runner {
    pub(super) async fn verify_restart(&self, scratch: PathBuf, cx: &mut AsyncApp) -> Result<()> {
        // A display-only menu has no control directory, so these captures
        // cannot issue requests to a developer supervisor.
        let original = self.update(cx, |client, _, _| client.locale)?;
        self.click(cx, "title-main-menu")?;
        self.assert_visible(cx, "dev-title", false)?;
        self.key(cx, "escape")?;
        for (locale, suffix) in [(original, ""), (fuzukue_i18n::Locale::JAPANESE, "-ja")] {
            for (name, phase, detail, source) in [
                ("services", "services", "10a02aab1203", Some("upstream/main")),
                ("ready", "ready", "10a02aab1203", Some("upstream/main")),
                ("close", "close", "10a02aab1203", Some("upstream/main")),
                ("conflict", "conflict", "src/theme.rs · README.md", Some("upstream/main")),
                ("maintainer", "running", "10a02aab1203", Some("origin/main")),
                ("local", "running", "10a02aab1203", None),
            ] {
                self.update(cx, |client, _, cx| {
                    client.locale = locale;
                    let previous = if name == "local" { "" } else { "cfa33c124a" };
                    client.developer = Some(crate::developer::Panel::fixture(
                        phase, detail, source, previous,
                    ));
                    cx.notify();
                })?;
                self.assert_visible(cx, "developer-menu", false)?;
                self.click(cx, "title-main-menu")?;
                self.click(cx, "dev-title")?;
                for id in ["developer-menu", "head", "sync", "pending", "previous"] {
                    self.assert_visible(cx, id, true)?;
                }
                self.capture(cx, &format!("restart-developer-{name}{suffix}.png"))?;
                self.key(cx, "escape")?;
                self.assert_visible(cx, "main-menu-bar", false)?;
            }
        }
        self.update(cx, |client, _, cx| {
            client.locale = original;
            client.developer = None;
            cx.notify();
        })?;
        let binaries =
            PathBuf::from(std::env::var_os(BINARIES).context("Missing server binaries")?);
        self.verify_history_restart(&binaries, &scratch.join("history"), cx)
            .await?;
        self.verify_protection_restart(&binaries, &scratch.join("protection"), cx)
            .await
    }

    fn paste(&self, text: &str, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.into()))
        })?;
        self.key(cx, "ctrl-v")
    }

    fn replace_text(&self, text: &str, cx: &mut AsyncApp) -> Result<()> {
        self.key(cx, "ctrl-a")?;
        self.paste(text, cx)
    }

    fn clear_text(&self, cx: &mut AsyncApp) -> Result<()> {
        self.key(cx, "ctrl-a")?;
        self.key(cx, "backspace")
    }

    async fn window(&self, address: SocketAddr, count: usize, cx: &mut AsyncApp) -> Result<Self> {
        let window = self.open_client_window(address, cx)?;
        window
            .wait(cx, "server tabs in a new window", |view| {
                !view.tab_busy && !view.fetching && view.tabs.len() == count
            })
            .await?;
        Ok(window)
    }

    fn remove(self, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |_, window, _| window.remove_window())
    }

    async fn select(&self, tab: &EditorTab, cx: &mut AsyncApp) -> Result<usize> {
        self.wait(cx, "tab listed in this window", |view| {
            !view.tab_busy && view.tab_index(&tab.target).is_some()
        })
        .await?;
        let index = self.update(cx, |view, _, _| view.tab_index(&tab.target).unwrap())?;
        self.select_sidebar_tab(cx, index).await?;
        Ok(index)
    }

    async fn close(&self, tab: &EditorTab, cx: &mut AsyncApp) -> Result<()> {
        let index = self.select(tab, cx).await?;
        self.close_sidebar_tab(cx, index).await
    }

    async fn wait_closed(&self, tab: &EditorTab, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "tab closed", |view| {
            !view.tab_busy && view.tab_index(&tab.target).is_none()
        })
        .await
    }

    async fn wait_source(&self, tab: &EditorTab, text: &str, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            let ready = self.update(cx, |view, _, cx| {
                !view.tab_busy
                    && view.tab_index(&tab.target).is_some_and(|index| {
                        view.tabs[index].viewer.as_ref().is_some_and(|viewer| {
                            let viewer = viewer.read(cx);
                            viewer.shot_content_ready() && viewer.shot_working_source(cx) == text
                        })
                    })
            })?;
            if ready {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Waiting for document {text:?}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    /// Type over the whole source of the selected document.
    async fn edit_source(
        &self,
        tab: &EditorTab,
        original: &str,
        text: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait_source(tab, original, cx).await?;
        self.wait_document_button(cx, "toggle-document-source")
            .await?;
        self.click(cx, "toggle-document-source")?;
        self.wait_document_button(cx, "document-source-editor")
            .await?;
        self.replace_text(text, cx)?;
        self.wait_source(tab, text, cx).await
    }

    fn unsaved(&self, tab: &EditorTab, cx: &mut AsyncApp) -> Result<bool> {
        self.update(cx, |view, _, cx| {
            view.tab_index(&tab.target)
                .is_some_and(|index| view.tabs[index].has_unsaved_changes(cx))
        })
    }

    async fn wait_memo(&self, tab: &EditorTab, text: &str, cx: &mut AsyncApp) -> Result<()> {
        let start = Instant::now();
        loop {
            let ready = self.update(cx, |view, _, cx| {
                !view.tab_busy
                    && view.tab_index(&tab.target).is_some_and(|index| {
                        view.tabs[index].memo.as_ref().is_some_and(|memo| {
                            !memo.saving
                                && memo.saved_text() == text
                                && memo.input.read(cx).value().as_ref() == text
                        })
                    })
            })?;
            if ready {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "Waiting for memo {text:?}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    fn memo_input(&self, tab: &EditorTab, cx: &mut AsyncApp) -> Result<String> {
        self.update(cx, |view, _, cx| {
            view.tab_index(&tab.target)
                .and_then(|index| view.tabs[index].memo.as_ref())
                .map(|memo| memo.input.read(cx).value().to_string())
        })?
        .context("Memo editor is missing")
    }

    fn composer(&self, thread: &str, cx: &mut AsyncApp) -> Result<String> {
        self.update(cx, |view, _, cx| {
            view.drafts[thread].input.read(cx).value().to_string()
        })
    }

    async fn wait_history(&self, thread: &str, message: &str, cx: &mut AsyncApp) -> Result<()> {
        let reply = format!("Fixture reply: {message}");
        self.wait(cx, "conversation history", |view| {
            !view.tab_busy
                && rows_match(
                    view,
                    thread,
                    &[(Role::User, message), (Role::Reply, &reply)],
                )
        })
        .await
    }

    async fn get_fixture_result(&self, thread: &str, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "restored fixture result link", |view| {
            view.selected.as_deref() == Some(thread)
                && view.transcript.as_ref().is_some_and(|transcript| {
                    transcript.lines.iter().any(|line| line.result_id.as_deref() == Some("fixture-result"))
                })
        }).await?;
        let index = self
            .update(cx, |view, _, _| {
                view.transcript.as_ref().and_then(|transcript| {
                    transcript
                        .lines
                        .iter()
                        .position(|line| line.result_id.as_deref() == Some("fixture-result"))
                })
            })?
            .context("The restored conversation lost its result link")?;
        self.click(cx, &format!("result-{index}"))?;
        let key = (thread.to_owned(), "fixture-result".to_owned());
        self.wait(cx, "result content", |view| {
            view.results
                .get(&key)
                .is_some_and(|text| text.contains("Fixture result content"))
        })
        .await
    }

    /// Search, Ctrl+Shift+T, and close confirmation after the server and client restart.
    async fn verify_history_restart(
        &self,
        binaries: &Path,
        scratch: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        const MESSAGE: &str = "Summarize the restart";
        const MEMO: &str = "Restart memo\n\nA marmalade fragment.";
        const SOURCE: &str = "# Field notes\n\nThe restart keeps this line.\n";
        let root = scratch.join("documents");
        fs::create_dir_all(&root)?;
        fs::write(root.join("field-notes.md"), SOURCE)?;
        git_init(&root)?;
        let command = || {
            let mut command = Command::new(binaries.join("fuzukue-server"));
            command
                .arg(scratch.join("state.json"))
                .env("FUZUKUE_SERVER_FIXTURE_ADDRESS", "127.0.0.1:0")
                .env("FUZUKUE_SERVER_FIXTURE_DOCUMENTS", &root)
                .env("FUZUKUE_SERVER_FIXTURE_EVENT_INTERVAL_MS", "0");
            command
        };
        let (server, address) = start_server(&mut command(), &scratch.join("server-1.log")).await?;
        let upstream = Arc::new(Mutex::new(address));
        let link = Link::open(upstream.clone()).await?;

        let thread = seed(address, "Restart results", MESSAGE).await?;
        let memo = new_memo(address, "history-memo", MEMO).await?;
        let document =
            new_document(address, "fixture-toryo", "documents", "field-notes.md").await?;
        let conversation = open_target(
            address,
            EditorTabTarget::Conversation {
                thread_id: thread.clone(),
            },
            "history-conversation",
        )
        .await?;

        let first = self.window(link.address, 3, cx).await?;
        first.select(&conversation, cx).await?;
        first.wait_history(&thread, MESSAGE, cx).await?;
        first.get_fixture_result(&thread, cx).await?;
        for tab in [&document, &memo, &conversation] {
            first.close(tab, cx).await?;
            first.wait_closed(tab, cx).await?;
        }
        first.remove(cx)?;

        drop(server);
        let (server, address) = start_server(&mut command(), &scratch.join("server-2.log")).await?;
        check_recent(address, &["field-notes.md"]).await?;
        *upstream.lock().unwrap() = address;
        let fresh = self.window(link.address, 0, cx).await?;
        for (query, id) in [
            ("Restart results", format!("thread-{thread}")),
            ("marmalade", format!("memo-result-{}", target_id(&memo))),
            ("field-notes", format!("document-{}", target_id(&document))),
        ] {
            fresh.search(cx, query).await?;
            fresh.wait_document_button(cx, &id).await?;
        }
        fresh.capture(cx, "restart-search.png")?;
        ensure!(
            open_tabs(address).await?.is_empty(),
            "Searching reopened an explicitly closed tab"
        );

        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_history(&thread, MESSAGE, cx).await?;
        fresh.get_fixture_result(&thread, cx).await?;
        fresh.capture(cx, "restart-restored-conversation-result.png")?;
        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_memo(&memo, MEMO, cx).await?;
        fresh.capture(cx, "restart-restored-memo.png")?;
        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_source(&document, SOURCE, cx).await?;
        fresh.capture(cx, "restart-restored-document.png")?;
        wait_open(
            address,
            &[&conversation, &memo, &document],
            "Ctrl+Shift+T after restart",
        )
        .await?;

        // Unsaved document: keep editing, then discard.
        let edited = "# Field notes\n\nUnsaved after the restart.\n";
        fresh.edit_source(&document, SOURCE, edited, cx).await?;
        fresh.close(&document, cx).await?;
        fresh.wait_document_button(cx, "keep-editing").await?;
        fresh.capture(cx, "restart-unsaved-document.png")?;
        fresh.click(cx, "keep-editing")?;
        ensure!(
            fresh.unsaved(&document, cx)?,
            "Keep editing lost the document draft"
        );
        fresh.close(&document, cx).await?;
        fresh.click(cx, "discard-and-close")?;
        fresh.wait_closed(&document, cx).await?;
        ensure!(
            fs::read_to_string(root.join("field-notes.md"))? == SOURCE,
            "Discard wrote the file"
        );
        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_source(&document, SOURCE, cx).await?;
        ensure!(
            !fresh.unsaved(&document, cx)?,
            "A discarded draft came back"
        );

        // Unsaved memo: another writer makes this window's save fail.
        fresh.select(&memo, cx).await?;
        let current = open_tabs(address)
            .await?
            .into_iter()
            .find(|tab| tab.target == memo.target)
            .context("Restored memo is missing")?;
        let external = "Restart memo\n\nSaved elsewhere.";
        save_memo(address, &current, external).await?;
        fresh.replace_text("Restart memo\n\nUnsaved here.", cx)?;
        fresh
            .wait(cx, "rejected memo save", |view| {
                view.tab_index(&memo.target).is_some_and(|index| {
                    view.tabs[index]
                        .memo
                        .as_ref()
                        .is_some_and(|memo| !memo.saving)
                })
            })
            .await?;
        fresh.close(&memo, cx).await?;
        fresh.wait_document_button(cx, "keep-editing").await?;
        fresh.capture(cx, "restart-unsaved-memo.png")?;
        fresh.click(cx, "keep-editing")?;
        ensure!(
            fresh.memo_input(&memo, cx)?.ends_with("Unsaved here."),
            "Keep editing lost the memo"
        );
        fresh.close(&memo, cx).await?;
        fresh.click(cx, "discard-and-close")?;
        fresh.wait_closed(&memo, cx).await?;
        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_memo(&memo, external, cx).await?;

        // A conversation draft stays with its window, so closing asks nothing.
        fresh.select(&conversation, cx).await?;
        fresh.paste("Unsent after restart", cx)?;
        fresh.close(&conversation, cx).await?;
        fresh.wait_closed(&conversation, cx).await?;
        ensure!(
            !fresh.editor_element(cx, "keep-editing")?,
            "A conversation draft asked to discard"
        );
        fresh.key(cx, "ctrl-shift-t")?;
        fresh.wait_history(&thread, MESSAGE, cx).await?;
        ensure!(
            fresh.composer(&thread, cx)? == "Unsent after restart",
            "Restore lost the composer draft"
        );
        fresh.clear_text(cx)?;

        for tab in [&document, &memo, &conversation] {
            fresh.close(tab, cx).await?;
            fresh.wait_closed(tab, cx).await?;
        }
        fresh.remove(cx)?;
        drop(server);
        let (_server, address) =
            start_server(&mut command(), &scratch.join("server-3.log")).await?;
        *upstream.lock().unwrap() = address;
        let last = self.window(link.address, 0, cx).await?;
        last.search(cx, "Restart results").await?;
        last.click(cx, &format!("thread-{thread}"))?;
        last.wait_history(&thread, MESSAGE, cx).await?;
        last.get_fixture_result(&thread, cx).await?;
        last.search(cx, "Saved elsewhere").await?;
        last.click(cx, &format!("memo-result-{}", target_id(&memo)))?;
        last.wait_memo(&memo, external, cx).await?;
        last.search(cx, "field-notes").await?;
        last.click(cx, &format!("document-{}", target_id(&document)))?;
        last.wait_source(&document, SOURCE, cx).await?;
        wait_open(
            address,
            &[&conversation, &memo, &document],
            "search reopens original identities",
        )
        .await?;
        last.remove(cx)
    }

    /// Persisted protection, inactivity closes while disconnected, and offline recovery.
    async fn verify_protection_restart(
        &self,
        binaries: &Path,
        scratch: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let root = scratch.join("documents");
        let home = scratch.join("home");
        fs::create_dir_all(&root)?;
        fs::create_dir_all(&home)?;
        for name in ["draft.md", "clean.md", "offline.md"] {
            fs::write(root.join(name), format!("# {name}\n"))?;
        }
        git_init(&root)?;

        // Unix socket addresses are short, so the endpoint cannot live in the scratch tree.
        let endpoint = tempfile::Builder::new().prefix("fz-").tempdir_in("/tmp")?;
        let key = scratch.join("owner-key");
        let mut toryo = Process(
            Command::new(binaries.join("toryo-server"))
                .arg(endpoint.path().join("toryo"))
                .args(["fixture", "--agent-owner", "--owner-key-file"])
                .arg(&key)
                .env("TMPDIR", endpoint.path())
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let mut socket = String::new();
        std::io::BufReader::new(toryo.0.stdout.take().context("Missing Toryo output")?)
            .read_line(&mut socket)?;
        let socket = socket.trim().to_owned();
        ensure!(!socket.is_empty(), "The Toryo fixture did not start");
        let mut owner = Command::new(binaries.join("toryo"))
            .arg(&socket)
            .arg(&key)
            .arg("owner")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let register = serde_json::json!({
            "op": "register_workspace",
            "request": "restart-root",
            "root": root.as_os_str().as_encoded_bytes(),
            "settings": {"slots": 1, "allowed_ignored_inputs": []},
        });
        writeln!(
            owner.stdin.take().context("Missing owner input")?,
            "{register}"
        )?;
        let owner = owner.wait_with_output()?;
        let registered: serde_json::Value = serde_json::from_slice(&owner.stdout)?;
        let workspace = registered["value"]["accepted"]["id"]
            .as_str()
            .with_context(|| format!("Could not register the workspace: {registered}"))?
            .to_owned();
        let quoted = |path: &Path| serde_json::to_string(path);
        fs::write(
            home.join("config.toml"),
            format!(
                "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'fixture-toryo'\n\
                 distro = 'fixture'\nuser = 'fixture'\nbridge = {}\nsocket = {}\n\
                 owner_key_file = {}\nproject_workspace = {}\nproject_model = 'fixture'\n",
                quoted(&binaries.join("toryo-server"))?,
                serde_json::to_string(&socket)?,
                quoted(&key)?,
                serde_json::to_string(&workspace)?,
            ),
        )?;
        let database = home.join("conversations.sqlite3");
        let command = || {
            let mut command = Command::new(binaries.join("fuzukue-server"));
            command.args(["serve", "--home"]).arg(&home);
            command
        };
        let (server, address) = start_server(&mut command(), &scratch.join("server-1.log")).await?;

        let pending = new_memo(address, "pending", "Pending memo").await?;
        let offline_memo = new_memo(address, "offline", "Offline memo").await?;
        let closed = new_memo(address, "closed", "Closed elsewhere").await?;
        let parking = new_memo(address, "parking", "Parking memo").await?;
        let pinned = new_memo(address, "pinned", "Pinned memo").await?;
        let clean_memo = new_memo(address, "clean", "Clean memo").await?;
        let draft = new_document(address, "fixture-toryo", &workspace, "draft.md").await?;
        let clean_document = new_document(address, "fixture-toryo", &workspace, "clean.md").await?;
        let offline_document =
            new_document(address, "fixture-toryo", &workspace, "offline.md").await?;
        let thread = match send_request(
            address,
            &Request::CreateThread {
                title: "Unsent reply".into(),
            },
        )
        .await?
        {
            Response::Thread { thread } => thread.id,
            response => return Err(unexpected(response)),
        };
        let conversation = open_target(
            address,
            EditorTabTarget::Conversation {
                thread_id: thread.clone(),
            },
            "unsent",
        )
        .await?;
        expect_tab(
            address,
            Request::SetEditorTabPinned {
                tab: pinned.clone(),
                pinned: true,
                client_request_id: "pin".into(),
            },
        )
        .await?;
        let all = [
            &pending,
            &offline_memo,
            &closed,
            &parking,
            &pinned,
            &clean_memo,
            &draft,
            &clean_document,
            &offline_document,
            &conversation,
        ];

        let upstream = Arc::new(Mutex::new(address));
        let link_a = Link::open(upstream.clone()).await?;
        let link_b = Link::open(upstream.clone()).await?;
        let link_c = Link::open(upstream.clone()).await?;
        let link_d = Link::open(upstream.clone()).await?;
        let a = self.window(link_a.address, all.len(), cx).await?;
        let b = self.window(link_b.address, all.len(), cx).await?;
        let c = self.window(link_c.address, all.len(), cx).await?;
        let d = self.window(link_d.address, all.len(), cx).await?;

        // B: an unsent reply in a background tab, then a clean memo in front.
        b.select(&conversation, cx).await?;
        b.paste("Reply kept in window B", cx)?;
        b.select(&offline_memo, cx).await?;
        b.wait_memo(&offline_memo, "Offline memo", cx).await?;
        c.select(&closed, cx).await?;
        c.wait_memo(&closed, "Closed elsewhere", cx).await?;
        d.select(&offline_document, cx).await?;
        d.wait_source(&offline_document, "# offline.md\n", cx)
            .await?;
        d.wait_document_button(cx, "toggle-document-source").await?;
        d.click(cx, "toggle-document-source")?;
        d.wait_document_button(cx, "document-source-editor").await?;

        // A: a stalled memo save and a document draft, both left in the background.
        a.select(&pending, cx).await?;
        link_a.hold_saves.store(true, Ordering::SeqCst);
        a.replace_text("Pending memo saved later", cx)?;
        a.select(&draft, cx).await?;
        a.edit_source(
            &draft,
            "# draft.md\n",
            "# draft.md\n\nDraft kept in window A.\n",
            cx,
        )
        .await?;
        a.select(&parking, cx).await?;

        let mut protected = vec![
            (target_id(&pending).to_owned(), 1, 1),
            (target_id(&draft).to_owned(), 1, 0),
            (target_id(&conversation).to_owned(), 1, 0),
        ];
        protected.sort();
        wait_protection(&database, &protected).await?;

        // C types after losing its connection. A then closes that memo explicitly.
        link_c.disconnect();
        c.replace_text("Typed offline in a memo closed elsewhere", cx)?;
        a.close(&closed, cx).await?;
        a.wait_closed(&closed, cx).await?;
        a.select(&parking, cx).await?;

        // B and D type their first draft while disconnected.
        link_b.disconnect();
        link_d.disconnect();
        b.replace_text("Offline memo first typed offline", cx)?;
        let offline_source = "# offline.md\n\nFirst typed offline in window D.\n";
        d.replace_text(offline_source, cx)?;
        d.wait_source(&offline_document, offline_source, cx).await?;
        link_a.disconnect();
        wait_protection(&database, &protected).await?;

        drop(server);
        python(AGE, &database)?;
        let (server, address) = start_server(&mut command(), &scratch.join("server-2.log")).await?;
        check_recent(address, &["offline.md", "clean.md", "draft.md"]).await?;
        *upstream.lock().unwrap() = address;
        let retained = [&pending, &draft, &conversation, &pinned];
        wait_open(
            address,
            &retained,
            "inactivity close after restart, all windows disconnected",
        )
        .await?;
        smol::Timer::after(Duration::from_secs(3)).await;
        wait_open(address, &retained, "protected tabs remain").await?;

        link_b.connect();
        wait_open(
            address,
            &[&pending, &draft, &conversation, &pinned, &offline_memo],
            "offline memo draft reopens its tab",
        )
        .await?;
        b.wait_memo(&offline_memo, "Offline memo first typed offline", cx)
            .await?;
        ensure!(
            memo_text(address, &offline_memo).await?.0 == "Offline memo first typed offline",
            "The recovered memo was not saved"
        );
        ensure!(generation(address, &offline_memo).await? == offline_memo.generation + 1);
        ensure!(
            b.composer(&thread, cx)? == "Reply kept in window B",
            "Window B lost its reply"
        );
        b.capture(cx, "restart-offline-memo-recovered.png")?;

        link_d.connect();
        wait_open(
            address,
            &[
                &pending,
                &draft,
                &conversation,
                &pinned,
                &offline_memo,
                &offline_document,
            ],
            "offline document draft reopens its tab",
        )
        .await?;
        d.wait(cx, "recovered document opening", |view| {
            !view.tab_busy
                && view
                    .tab_index(&offline_document.target)
                    .is_some_and(|index| {
                        view.tabs[index].opening.generation == offline_document.generation + 1
                    })
        })
        .await?;
        d.wait_source(&offline_document, offline_source, cx).await?;
        ensure!(
            d.unsaved(&offline_document, cx)?,
            "Recovery lost the offline document draft"
        );
        d.capture(cx, "restart-offline-document-recovered.png")?;

        link_c.connect();
        // Longer than the client's reconnect delay.
        smol::Timer::after(Duration::from_secs(5)).await;
        wait_open(
            address,
            &[
                &pending,
                &draft,
                &conversation,
                &pinned,
                &offline_memo,
                &offline_document,
            ],
            "the explicitly closed memo stays closed",
        )
        .await?;
        ensure!(
            memo_text(address, &closed).await?.0 == "Closed elsewhere",
            "A closed memo was written"
        );
        ensure!(
            c.memo_input(&closed, cx)? == "Typed offline in a memo closed elsewhere",
            "Window C lost its local text"
        );
        c.capture(cx, "restart-closed-elsewhere.png")?;

        ensure!(
            memo_text(address, &pending).await?.0 == "Pending memo",
            "The stalled save was delivered"
        );
        link_a.connect();
        link_a.hold_saves.store(false, Ordering::SeqCst);
        a.wait_memo(&pending, "Pending memo saved later", cx)
            .await?;
        ensure!(memo_text(address, &pending).await?.0 == "Pending memo saved later");
        ensure!(generation(address, &pending).await? == pending.generation);
        ensure!(generation(address, &draft).await? == draft.generation);
        ensure!(a.unsaved(&draft, cx)?, "Window A lost its document draft");

        // Clear every protection. The formerly protected tabs may now expire.
        let draft_source = "# draft.md\n\nDraft kept in window A.\n";
        a.select(&draft, cx).await?;
        a.wait_document_button(cx, "save-document-source").await?;
        a.click(cx, "save-document-source")?;
        wait_file(&root.join("draft.md"), draft_source).await?;
        d.select(&offline_document, cx).await?;
        d.wait_document_button(cx, "save-document-source").await?;
        d.click(cx, "save-document-source")?;
        wait_file(&root.join("offline.md"), offline_source).await?;
        b.select(&conversation, cx).await?;
        b.clear_text(cx)?;
        wait_protection(&database, &[]).await?;
        for link in [&link_a, &link_b, &link_c, &link_d] {
            link.disconnect();
        }
        drop(server);
        python(AGE, &database)?;
        let (_server, address) =
            start_server(&mut command(), &scratch.join("server-3.log")).await?;
        wait_open(
            address,
            &[&pinned],
            "cleared protections expire after restart",
        )
        .await?;
        for window in [a, b, c, d] {
            window.remove(cx)?;
        }

        let saved = serde_json::to_string(&Saved {
            pinned,
            memos: vec![
                (pending, "Pending memo saved later".into()),
                (offline_memo, "Offline memo first typed offline".into()),
                (closed, "Closed elsewhere".into()),
            ],
            documents: vec![
                (draft, "draft.md".into(), draft_source.into()),
                (offline_document, "offline.md".into(), offline_source.into()),
            ],
            conversation: (conversation, "Unsent reply".into()),
        })?;
        let executable = std::env::current_exe()?;
        let output = self.output.clone();
        let status = smol::unblock(move || {
            Command::new(executable)
                .arg("--headless-shot")
                .arg(output)
                .arg(address.to_string())
                .env_remove(SCRATCH)
                .env(SAVED, saved)
                .status()
        })
        .await?;
        ensure!(
            status.success(),
            "The new client process exited with {status}"
        );
        Ok(())
    }

    /// Runs in a new client process after every window of the old one is gone.
    pub(super) async fn verify_saved(
        &self,
        address: SocketAddr,
        saved: Saved,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "only the pinned tab at startup", |view| {
            !view.tab_busy
                && !view.fetching
                && view.tabs.len() == 1
                && view.tabs[0].opening == saved.pinned
                && view.tabs[0].pinned
        })
        .await?;
        let mut expected = vec![saved.pinned.clone()];
        for (memo, text) in &saved.memos {
            self.search(cx, text).await?;
            self.click(cx, &format!("memo-result-{}", target_id(memo)))?;
            self.wait_memo(memo, text, cx).await?;
            expected.push(memo.clone());
        }
        for (document, name, text) in &saved.documents {
            self.search(cx, name).await?;
            self.click(cx, &format!("document-{}", target_id(document)))?;
            self.wait_source(document, text, cx).await?;
            expected.push(document.clone());
        }
        let (conversation, title) = &saved.conversation;
        self.search(cx, title).await?;
        self.click(cx, &format!("thread-{}", target_id(conversation)))?;
        self.wait(cx, "saved conversation", |view| {
            !view.tab_busy && view.selected.as_deref() == Some(target_id(conversation))
        })
        .await?;
        expected.push(conversation.clone());
        wait_open(
            address,
            &expected.iter().collect::<Vec<_>>(),
            "restored in a new client process",
        )
        .await?;
        self.capture(cx, "restart-restored-in-new-process.png")
    }
}

async fn generation(address: SocketAddr, tab: &EditorTab) -> Result<i64> {
    open_tabs(address)
        .await?
        .into_iter()
        .find(|open| open.target == tab.target)
        .map(|open| open.generation)
        .context("The tab is not open")
}

async fn wait_protection(database: &Path, expected: &[(String, i64, i64)]) -> Result<()> {
    let start = Instant::now();
    loop {
        let found: Vec<(String, i64, i64)> = serde_json::from_str(&python(PROTECTION, database)?)?;
        if found == expected {
            println!("persisted protection: {found:?}");
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "Waiting for protection {expected:?}, got {found:?}"
        );
        smol::Timer::after(Duration::from_millis(100)).await;
    }
}
