//! State shared by the opt-in Toryo delegation route.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use toryo_core::{AgentRequest, JobId, RequestId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Backend {
    Existing,
    Toryo,
}

pub(super) fn backend(value: Option<&str>) -> Result<Backend> {
    match value {
        None | Some("") => Ok(Backend::Existing),
        Some("toryo") => Ok(Backend::Toryo),
        Some(_) => anyhow::bail!("Unsupported delegation backend selector"),
    }
}

/// Durable submission identity. Credentials and the scoped MCP endpoint stay in memory.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Submission {
    pub delegate: String,
    pub socket: PathBuf,
    pub request_id: RequestId,
    pub input: AgentRequest,
    pub job: Option<JobId>,
}

fn path(dir: &Path, delegate: &str) -> PathBuf {
    let digest = Sha256::digest(delegate.as_bytes());
    dir.join("toryo-delegates").join(format!("{digest:x}.json"))
}

pub(super) fn load(dir: &Path, delegate: &str) -> Result<Option<Submission>> {
    let path = path(dir, delegate);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let record: Submission = serde_json::from_slice(&bytes).context("Invalid Toryo submission record")?;
    ensure!(record.delegate == delegate, "Toryo submission belongs to a different delegation");
    Ok(Some(record))
}

pub(super) fn save(dir: &Path, record: &Submission) -> Result<()> {
    let path = path(dir, &record.delegate);
    let parent = path.parent().context("Missing Toryo record directory")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, record)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toryo_core::{AgentAdapter, AgentPermissions, Mode, SnapshotId, WorkspaceId};

    #[test]
    fn selector_defaults_to_existing_and_rejects_unknown_values() {
        assert_eq!(backend(None).unwrap(), Backend::Existing);
        assert_eq!(backend(Some("toryo")).unwrap(), Backend::Toryo);
        assert!(backend(Some("unknown")).is_err());
    }

    #[test]
    fn association_keeps_submission_identity_across_updates() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = Submission {
            delegate: "delegate:fixture".into(),
            socket: "/run/user/1000/toryo.sock".into(),
            request_id: RequestId("stable-submit".into()),
            input: AgentRequest {
                workspace: WorkspaceId("workspace".into()),
                snapshot: SnapshotId("snapshot".into()),
                adapter: AgentAdapter::Codex,
                model: "model".into(),
                instruction: "inspect".into(),
                developer_instructions: None,
                effort: None,
                mcp_tools: None,
                fast: false,
                permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
            },
            job: None,
        };
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record.clone()));
        record.job = Some(JobId("agent-1".into()));
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record));
    }
}
