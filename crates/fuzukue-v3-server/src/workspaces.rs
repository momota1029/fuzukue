//! Per-turn read access for a launcher-owned desktop. The MCP process gets
//! a short-lived handle to a fixed catalog, never a desktop credential.
//! Peer requests travel back over the client's ask connection. This also
//! works when WSL cannot initiate a connection to Windows.
use super::Server;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{wire, DesktopChat, Reply, WorkspaceQuery};
use std::{
    collections::BTreeMap,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

type Call = (WorkspaceQuery, mpsc::Sender<Reply>);
pub type Relay = mpsc::Receiver<Call>;
#[derive(Default, Clone)]
pub struct Tickets(Arc<Mutex<BTreeMap<String, Access>>>);
struct Access {
    names: Vec<String>,
    forward: Option<mpsc::Sender<Call>>,
}
pub struct Lease {
    tickets: Tickets,
    id: String,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.tickets.0.lock().unwrap().remove(&self.id);
    }
}
impl Server {
    pub fn workspace_access(
        &self,
        desktop: DesktopChat,
        relay: &mut Option<Relay>,
    ) -> Result<Option<(fuzukue_v3_chat::Desktop, Lease)>> {
        ensure!(
            self.desktop.as_ref() == Some(&desktop.key),
            "Unknown desktop"
        );
        let folders = self.folders();
        let mut names = folders.readable_workspaces();
        let forward = if desktop.peers.is_empty() {
            None
        } else {
            ensure!(
                desktop.peers.len() <= 256
                    && desktop.peers.iter().all(|n| n.len() <= 384
                        && !n.chars().any(char::is_control)
                        && n.split_once(':')
                            .is_some_and(|(host, alias)| !host.is_empty()
                                && fuzukue_v3_chat::project_component(alias))),
                "Invalid desktop catalog"
            );
            names.extend(desktop.peers);
            let (tx, rx) = mpsc::channel();
            *relay = Some(rx);
            Some(tx)
        };
        if names.is_empty() {
            return Ok(None);
        }
        names.sort();
        names.dedup();
        let ticket = format!("{:032x}", rand::random::<u128>());
        self.tickets.0.lock().unwrap().insert(
            ticket.clone(),
            Access {
                names: names.clone(),
                forward,
            },
        );
        let lease = Lease {
            tickets: self.tickets.clone(),
            id: ticket.clone(),
        };
        Ok(Some((
            fuzukue_v3_chat::Desktop {
                address: self.address,
                ticket,
                names,
            },
            lease,
        )))
    }

    pub fn workspace_page(&self, key: String, query: WorkspaceQuery) -> Result<Reply> {
        let name = &query.workspace;
        if self.desktop.as_ref() != Some(&key) {
            let forward = {
                let tickets = self.tickets.0.lock().unwrap();
                let access = tickets.get(&key).context("Workspace access expired")?;
                ensure!(access.names.contains(name), "Unknown workspace");
                access.forward.clone()
            };
            if name.contains(':') {
                let (tx, rx) = mpsc::channel();
                forward
                    .context("No peer")?
                    .send((query, tx))
                    .map_err(|_| anyhow::anyhow!("Peer disconnected"))?;
                return Ok(rx.recv_timeout(Duration::from_secs(25))?);
            }
        }
        // Re-resolve on every read so removal or a change of library takes
        // effect even while a model is working. Never resolve an arbitrary alias.
        let folders = self.folders();
        ensure!(folders.workspaces().contains(name), "Unknown workspace");
        let page = folders
            .project(name)?
            .query(&query.operation)
            .map_err(|_| anyhow::anyhow!("Workspace path unavailable or unsupported"))?;
        Ok(Reply::WorkspacePage { page })
    }
}

pub fn relay(pipe: &mut wire::Pipe, calls: Relay) -> Result<()> {
    loop {
        let call = match calls.recv_timeout(Duration::from_secs(15)) {
            Ok(call) => Some(call),
            Err(mpsc::RecvTimeoutError::Timeout) => None, // keep idle connections alive
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        wire::write(pipe, &call.as_ref().map(|(query, _)| query))?;
        let reply: Reply = wire::read(pipe)?;
        if let Some((_, tx)) = call {
            ensure!(
                matches!(reply, Reply::WorkspacePage { .. } | Reply::Error { .. }),
                "Unexpected peer response"
            );
            let _ = tx.send(reply);
        }
    }
}
