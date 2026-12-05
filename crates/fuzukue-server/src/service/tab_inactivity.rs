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
    clients: HashMap<String, LiveWindow>,
}

struct LiveWindow {
    connection: u64,
    checks: mpsc::Sender<Check>,
}

struct Check {
    tabs: Arc<Vec<EditorTab>>,
    reply: oneshot::Sender<Vec<EditorTab>>,
    finished: watch::Receiver<bool>,
}

struct Session<'a> {
    id: String,
    connection: u64,
    sessions: &'a DraftSessions,
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let mut sessions = self.sessions.0.lock().unwrap();
        if sessions
            .clients
            .get(&self.id)
            .is_some_and(|window| window.connection == self.connection)
        {
            sessions.clients.remove(&self.id);
            sessions.revision += 1;
        }
    }
}

impl Server {
    fn register_editor_draft_window(
        &self,
        id: String,
    ) -> Result<(Session<'_>, mpsc::Receiver<Check>)> {
        let mut sessions = self.draft_sessions.0.lock().unwrap();
        self.store.register_editor_draft_window(&id)?;
        sessions.revision += 1;
        let connection = sessions.revision;
        let (checks, receiver) = mpsc::channel(1);
        sessions
            .clients
            .insert(id.clone(), LiveWindow { connection, checks });
        Ok((
            Session {
                id,
                connection,
                sessions: &self.draft_sessions,
            },
            receiver,
        ))
    }

    pub(super) fn close_editor_draft_window(&self, id: &str) -> Result<()> {
        let mut sessions = self.draft_sessions.0.lock().unwrap();
        self.store.close_editor_draft_window(id)?;
        sessions.clients.remove(id);
        sessions.revision += 1;
        Ok(())
    }

    pub(super) async fn watch_editor_drafts(
        &self,
        window_id: Option<String>,
        input: &mut (impl AsyncBufRead + Unpin),
        output: &mut (impl AsyncWrite + Unpin),
    ) -> Result<()> {
        ensure!(
            window_id
                .as_ref()
                .is_none_or(|id| !id.is_empty() && id.len() <= 64),
            "Invalid editor draft window ID"
        );
        // A disconnected window can still contain local drafts. Keep its registration
        // until it reconnects or explicitly retires, including across a server restart.
        let id = window_id.unwrap_or_else(|| format!("legacy-{:032x}", rand::random::<u128>()));
        let (_session, mut checks) = self.register_editor_draft_window(id)?;
        send(output, Response::EditorTabDraftSession).await?;
        loop {
            let check = tokio::select! {
                biased;
                read = input.fill_buf() => {
                    ensure!(read?.is_empty(), "Unexpected editor draft check response");
                    return Ok(());
                }
                check = checks.recv() => check,
            };
            let Some(check) = check else { return Ok(()) };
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
                    .await?
                    == 0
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
        let checked_at = unix_seconds()?;
        let tabs = Arc::new(self.store.inactive_editor_tabs(checked_at)?);
        if tabs.is_empty() {
            return Ok(());
        }
        let (finished, _) = watch::channel(false);
        let (revision, replies) = {
            let sessions = self.draft_sessions.0.lock().unwrap();
            if sessions.clients.is_empty()
                || sessions.clients.len() != self.store.editor_draft_window_count()?
            {
                return Ok(());
            }
            let mut replies = Vec::with_capacity(sessions.clients.len());
            for client in sessions.clients.values() {
                let (reply, receiver) = oneshot::channel();
                if client
                    .checks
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
                                TabChange::Expire(tab, checked_at.min(unix_seconds()?))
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
