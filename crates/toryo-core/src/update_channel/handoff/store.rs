//! Durable handoff metadata is separate from the schema 1 installation state.

use super::{Journal, Phase};
use crate::update_channel::{atomic_write, read_json};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::MAX_METADATA,
    updater::{HandoffResult, Outcome},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
};

pub(in crate::update_channel) const JOURNAL_NAME: &str = "handoff-v1.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    journal: Journal,
    result: Option<HandoffResult>,
}

/// A journal location beneath a validated installation root. The caller must
/// authenticate the root and hold its installation lock throughout use.
pub struct JournalStore {
    path: PathBuf,
}

impl JournalStore {
    /// Find the fixed journal location without following a link or junction.
    pub fn open(root: &Path) -> Result<Self> {
        check_installation_root(root)?;
        Ok(Self {
            path: root.join(JOURNAL_NAME),
        })
    }

    /// Read and validate the journal and its co-written terminal result.
    pub fn read(&self) -> Result<Option<Journal>> {
        if !self.exists()? {
            return Ok(None);
        }
        let record: Record = read_json(&self.path)?;
        record.journal.validate()?;
        ensure!(
            record.result == result(&record.journal),
            "handoff result disagrees with its journal"
        );
        Ok(Some(record.journal))
    }

    /// Replace the journal and terminal result in one durable filesystem write.
    pub fn write(&self, journal: &Journal) -> Result<()> {
        journal.validate()?;
        self.exists()?;
        let bytes = serde_json::to_vec(&Record {
            journal: journal.clone(),
            result: result(journal),
        })?;
        ensure!(
            bytes.len() as u64 <= MAX_METADATA,
            "handoff journal exceeds the size limit"
        );
        atomic_write(&self.path, &bytes).context("write handoff journal")
    }

    fn exists(&self) -> Result<bool> {
        match fs::symlink_metadata(&self.path) {
            Ok(metadata) => {
                ensure!(
                    metadata.is_file() && !is_link(&metadata),
                    "handoff journal must be a regular file"
                );
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error).context("inspect handoff journal"),
        }
    }
}

fn result(journal: &Journal) -> Option<HandoffResult> {
    let outcome = match journal.phase {
        Phase::Committed => Outcome::Committed,
        Phase::Aborted | Phase::RolledBack => Outcome::RolledBack,
        _ => return None,
    };
    let request = &journal.plan.handoff;
    Some(HandoffResult {
        version: request.version,
        transaction_id: request.transaction_id.clone(),
        restart_nonce: request.restart_nonce.clone(),
        outcome,
    })
}

pub(in crate::update_channel) fn check_installation_root(root: &Path) -> Result<()> {
    check_directory(root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        let metadata = fs::symlink_metadata(root)?;
        // SAFETY: geteuid reads the calling process's effective user ID.
        let uid = unsafe { libc::geteuid() };
        ensure!(
            metadata.uid() == uid,
            "handoff root belongs to another user"
        );
        ensure!(
            metadata.mode() & 0o022 == 0,
            "the handoff root must exclude group and world writes"
        );
    }
    #[cfg(windows)]
    crate::windows::check_local_installation(root)?;
    Ok(())
}

pub(in crate::update_channel) fn check_directory(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute(),
        "handoff requires an absolute installation directory"
    );
    let mut directory = PathBuf::new();
    for component in path.components() {
        ensure!(
            !matches!(component, Component::CurDir | Component::ParentDir),
            "handoff requires a normalized installation directory"
        );
        directory.push(component);
        if matches!(component, Component::Normal(_) | Component::RootDir) {
            let metadata = fs::symlink_metadata(&directory)?;
            ensure!(
                metadata.is_dir() && !is_link(&metadata),
                "handoff directory contains a link or non-directory"
            );
        }
    }
    Ok(())
}

pub(in crate::update_channel) fn check_file(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !is_link(&metadata),
        "handoff file must be a regular file"
    );
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.is_symlink()
    }
}
