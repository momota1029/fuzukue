use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, ensure};
use fuzukue_server_protocol::{EditorTab, Request, Response};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite},
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

use super::{MAX_REQUEST, Server, send};
use crate::store::tabs::{TabChange, TabOutcome};

pub(super) const INTERVAL: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct DraftSessions(Mutex<Sessions>);

#[derive(Default)]
struct Sessions {
    revision: u64,
    clients: HashMap<u64, mpsc::Sender<Check>>,
}

struct Check {
    tabs: Arc<Vec<EditorTab>>,
    reply: oneshot::Sender<Vec<EditorTab>>,
    finished: watch::Receiver<bool>,
}

struct Session<'a> {
    id: u64,
    sessions: &'a DraftSessions,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let mut sessions = self.sessions.0.lock().unwrap();
        sessions.clients.remove(&self.id);
        sessions.revision += 1;
    }
}

impl DraftSessions {
    fn register(&self) -> (Session<'_>, mpsc::Receiver<Check>) {
        let mut sessions = self.0.lock().unwrap();
        sessions.revision += 1;
        let id = sessions.revision;
        let (sender, receiver) = mpsc::channel(1);
        sessions.clients.insert(id, sender);
        (Session { id, sessions: self }, receiver)
    }
}

impl Server {
    pub(super) async fn watch_editor_drafts(
        &self,
        input: &mut (impl AsyncBufRead + Unpin),
        output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        let (_session, mut checks) = self.draft_sessions.register();
        send(output, Response::EditorTabDraftSession).await?;
        loop {
            let check = tokio::select! {
                read = input.fill_buf() => {
                    ensure!(read?.is_empty(), "Unexpected editor draft check response");
                    return Ok(());
                }
                check = checks.recv() => check.expect("registered draft session"),
            };
            let Check {
                tabs,
                reply,
                mut finished,
            } = check;
            let completed = timeout(CHECK_TIMEOUT, async {
                send(
                    output,
                    Response::CheckEditorTabDrafts {
                        tabs: (*tabs).clone(),
                    },
                )
                .await?;
                let mut frame = Vec::new();
                if (&mut *input)
                    .take(MAX_REQUEST)
                    .read_until(b'\n', &mut frame)
                    .await? == 0
                {
                    return Ok(false);
                }
                ensure!(
                    frame.ends_with(b"\n"),
                    "Incomplete editor draft check response"
                );
                let Request::EditorTabDraftCheck { clean } = serde_json::from_slice(&frame)? else {
                    anyhow::bail!("Expected an editor draft check response");
                };
                let _ = reply.send(clean);
                tokio::select! {
                    read = input.fill_buf() => {
                        ensure!(read?.is_empty(), "Unexpected editor draft check response");
                        return Ok(false);
                    }
                    _ = finished.changed() => {}
                }
                let changed = *finished.borrow();
                send(output, Response::EditorTabDraftCheckFinished { changed }).await?;
                Ok::<_, anyhow::Error>(true)
            })
            .await;
            match completed {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) | Err(_) => return Ok(()),
                Ok(Err(error)) => return Err(error),
            }
        }
    }

    pub(super) async fn close_inactive_editor_tabs(&self) -> Result<()> {
        let tabs = Arc::new(self.store.inactive_editor_tabs(unix_seconds()?)?);
        if tabs.is_empty() {
            return Ok(());
        }
        let (finished, _) = watch::channel(false);
        let (revision, replies) = {
            let sessions = self.draft_sessions.0.lock().unwrap();
            if sessions.clients.is_empty() {
                return Ok(());
            }
            let mut replies = Vec::with_capacity(sessions.clients.len());
            for client in sessions.clients.values() {
                let (reply, receiver) = oneshot::channel();
                if client
                    .try_send(Check {
                        tabs: tabs.clone(),
                        reply,
                        finished: finished.subscribe(),
                    })
                    .is_err()
                {
                    return Ok(());
                }
                replies.push(receiver);
            }
            (sessions.revision, replies)
        };

        let clean = timeout(CHECK_TIMEOUT, async {
            let mut clean = (*tabs).clone();
            for reply in replies {
                let approved = reply.await?;
                clean.retain(|tab| approved.contains(tab));
            }
            Ok::<_, oneshot::error::RecvError>(clean)
        })
        .await;

        let mut changed = false;
        let result = (|| {
            if let Ok(Ok(clean)) = clean {
                // Keep membership stable until the generation, last use and work
                // checks have committed in the normal tab-close transaction.
                let sessions = self.draft_sessions.0.lock().unwrap();
                if sessions.revision == revision {
                    for tab in clean {
                        let request = format!("inactive:{:032x}", rand::random::<u128>());
                        if matches!(
                            self.store.change_editor_tab(
                                &request,
                                TabChange::Expire(tab, unix_seconds()?)
                            )?,
                            TabOutcome::Applied(_)
                        ) {
                            changed = true;
                        }
                    }
                }
            }
            Ok(())
        })();
        finished.send_replace(changed);
        if changed {
            self.announce_changes();
        }
        result
    }
}

fn unix_seconds() -> Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}
