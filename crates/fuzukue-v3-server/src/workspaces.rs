//! Per-turn access for a launcher-owned desktop. The MCP process gets
//! a short-lived handle to a fixed catalog, never a desktop credential.
//! Peer requests travel back over the client's ask connection. This also
//! works when WSL cannot initiate a connection to Windows.
use super::Server;
use anyhow::{ensure, Context, Result};
use fuzukue_v3::{
    wire, DesktopChat, PermissionMode, Reply, Suggestion, WorkspaceOp, WorkspaceQuery,
};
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
    write: bool,
    project: Option<(String, String)>,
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
        desktop: Option<DesktopChat>,
        relay: &mut Option<Relay>,
        mode: PermissionMode,
        file: &str,
        project: &str,
    ) -> Result<Option<(fuzukue_v3_chat::Desktop, Lease)>> {
        let (mut names, peers) = if let Some(desktop) = desktop {
            ensure!(
                self.desktop.as_ref() == Some(&desktop.key),
                "Unknown desktop"
            );
            (self.folders().readable_workspaces(), desktop.peers)
        } else if mode.automatic() && self.local_rpc && !project.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            return Ok(None);
        };
        let project = if !project.is_empty() && !names.iter().any(|n| n == project) {
            self.selected_project(file, project)?;
            names.push(project.to_owned());
            Some((file.to_owned(), project.to_owned()))
        } else {
            None
        };
        let forward = if peers.is_empty() {
            None
        } else {
            ensure!(
                peers.len() <= 256
                    && peers.iter().all(|n| n.len() <= 384
                        && !n.chars().any(char::is_control)
                        && n.split_once(':')
                            .is_some_and(|(host, alias)| !host.is_empty()
                                && fuzukue_v3_chat::project_component(alias))),
                "Invalid desktop catalog"
            );
            names.extend(peers);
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
                write: mode.automatic(),
                project,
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
        let mut bound = None;
        if self.desktop.as_ref() != Some(&key) {
            let forward = {
                let tickets = self.tickets.0.lock().unwrap();
                let access = tickets.get(&key).context("Workspace access expired")?;
                ensure!(access.names.contains(name), "Unknown workspace");
                if matches!(query.operation, WorkspaceOp::Apply { .. }) {
                    ensure!(access.write, "Read-only turn");
                }
                if let Some((file, project)) = &access.project {
                    if name == project {
                        bound = Some(file.clone());
                    }
                }
                access.forward.clone()
            };
            if name.contains(':') {
                let (tx, rx) = mpsc::channel();
                forward
                    .context("No peer")?
                    .send((query, tx))
                    .map_err(|_| anyhow::anyhow!("Peer disconnected"))?;
                return Ok(rx.recv_timeout(Duration::from_secs(600))?);
            }
        }
        // Re-resolve on every read so removal or a change of library takes
        // effect even while a model is working. Never resolve an arbitrary alias.
        let folders = {
            let store = self.store.lock().unwrap();
            if let Some(file) = bound {
                ensure!(store.thread(&file)?.project == *name, "Project changed");
            } else {
                ensure!(
                    store.folders.workspaces().contains(name),
                    "Unknown workspace"
                );
            }
            store.folders.clone()
        };
        if let WorkspaceOp::Apply { change } = query.operation {
            let revision = apply(&folders, name, &change)?;
            return Ok(Reply::WorkspacePage {
                page: serde_json::json!({"revision":revision}),
            });
        }
        let page = folders
            .project(name)?
            .query(&query.operation)
            .map_err(|_| anyhow::anyhow!("Workspace path unavailable or unsupported"))?;
        Ok(Reply::WorkspacePage { page })
    }
}

/// All write paths reuse the same validation, compare-and-swap and card
/// backups as the interactive review. Never accept a second target from
/// an embedded suggestion. The outer name may have a peer prefix.
pub(crate) fn apply(
    folders: &super::folders::Folders,
    name: &str,
    change: &Suggestion,
) -> Result<String> {
    let result = match change {
        Suggestion::Edit { edit, .. } => folders.apply_project_edit(name, edit)?,
        Suggestion::Migration {
            folder,
            source,
            map,
            previous,
            ..
        } => folders.save_migration(name, folder, source, map, previous.as_ref())?,
        Suggestion::Manuscript {
            name: leaf, source, ..
        } => {
            folders.project(name)?;
            ensure!(
                fuzukue_v3_chat::project_component(leaf) && !source.trim().is_empty(),
                "Invalid name"
            );
            crate::store::manuscript(leaf)?;
            use base64::Engine;
            folders.write(
                &format!("{name}/{leaf}"),
                None,
                base64::engine::general_purpose::STANDARD.encode(source),
            )?
        }
        _ => anyhow::bail!("Expected a file change"),
    };
    match result {
        Reply::Saved { revision } => Ok(revision),
        Reply::Conflict => anyhow::bail!("The source changed. Read it again before editing."),
        _ => anyhow::bail!("Missing save receipt"),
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
