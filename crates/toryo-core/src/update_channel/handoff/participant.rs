//! Pipe protocol for the Linux participant of a Windows handoff.

use super::{Journal, Plan};
use fuzukue_server_protocol::signed_update::MAX_METADATA;
use serde::{Deserialize, Serialize};

pub const MAX_PARTICIPANT_FRAME: u64 = MAX_METADATA * 2 + 4096;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub plan: Plan,
    pub signed_channel: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    ReadJournal,
    WriteJournal { journal: Box<Journal> },
    CheckCohort { target: bool },
    Switch { target: bool },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Accepted,
    Journal { journal: Option<Box<Journal>> },
}

#[cfg(target_os = "linux")]
pub(super) mod linux {
    use super::*;
    use crate::update_channel::{
        handoff::{identifier, store::check_file, Host, Phase},
        read_bytes, HandoffInstallation,
    };
    use anyhow::{ensure, Context, Result};
    use serde::de::DeserializeOwned;
    use std::{
        io::{self, BufRead, Read, Write},
        path::Path,
    };

    pub(in crate::update_channel) fn serve(root: &Path) -> Result<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let distro =
            std::env::var("WSL_DISTRO_NAME").context("handoff participant requires WSL")?;
        session(root, &distro, stdin.lock(), stdout.lock())
    }

    pub(crate) fn session(
        root: &Path,
        distro: &str,
        mut input: impl BufRead,
        mut output: impl Write,
    ) -> Result<()> {
        let installation = HandoffInstallation::lock(root)?;
        let hello: Hello = receive(&mut input)?.context("missing participant hello")?;
        hello.plan.validate()?;
        let identity = root.join("handoff-install-id");
        check_file(&identity)?;
        let install_id = String::from_utf8(read_bytes(&identity)?)?;
        ensure!(
            identifier(&install_id) && install_id == hello.plan.install_id,
            "handoff installation identity mismatch"
        );
        // SAFETY: geteuid reads the calling process's effective user ID.
        let uid = unsafe { libc::geteuid() };
        let wsl = &hello.plan.wsl_identity;
        ensure!(
            distro == wsl.distribution && uid == wsl.uid && root == Path::new(&wsl.root),
            "handoff WSL identity mismatch"
        );
        let store = installation.journal_store()?;
        let prepared = Journal {
            plan: hello.plan.clone(),
            phase: Phase::Prepared,
            ready: None,
        };
        let envelope = hello.signed_channel.as_deref().map(str::as_bytes);
        send(&mut output, &Reply::Accepted)?;
        while let Some(request) = receive(&mut input)? {
            let current = store.read()?;
            ensure!(
                current
                    .as_ref()
                    .is_none_or(|record| record.plan == hello.plan),
                "WSL journal belongs to another handoff"
            );
            let reply = match request {
                Request::ReadJournal => {
                    installation.check(
                        current.as_ref().unwrap_or(&prepared),
                        Host::Wsl,
                        envelope,
                    )?;
                    Reply::Journal {
                        journal: current.map(Box::new),
                    }
                }
                Request::WriteJournal { journal } => {
                    ensure!(
                        journal.plan == hello.plan,
                        "journal update belongs to another handoff"
                    );
                    check_transition(current.as_ref(), &journal)?;
                    installation.check(&journal, Host::Wsl, envelope)?;
                    store.write(&journal)?;
                    Reply::Accepted
                }
                Request::CheckCohort { target } => {
                    ensure!(!target || current.is_some(), "WSL has no handoff journal");
                    installation.check(
                        current.as_ref().unwrap_or(&prepared),
                        Host::Wsl,
                        envelope,
                    )?;
                    installation.check_cohort(&hello.plan.wsl, target)?;
                    Reply::Accepted
                }
                Request::Switch { target } => {
                    let record = current.context("WSL has no handoff journal")?;
                    installation.switch(&record, Host::Wsl, envelope, target)?;
                    Reply::Accepted
                }
            };
            send(&mut output, &reply)?;
        }
        Ok(())
    }

    fn check_transition(current: Option<&Journal>, next: &Journal) -> Result<()> {
        use Phase::*;

        if current == Some(next) {
            return Ok(());
        }
        let legal = match (current.map(|record| record.phase), next.phase) {
            (None, Prepared | Aborted)
            | (Some(Prepared), Switching | RollbackIntent | Aborted)
            | (Some(Switching), CommitIntent | RollbackIntent)
            | (Some(RollbackIntent), RolledBack) => true,
            (Some(CommitIntent), Committed) => {
                current.is_some_and(|record| record.ready == next.ready)
            }
            _ => false,
        };
        ensure!(legal, "invalid WSL journal transition");
        Ok(())
    }

    fn receive<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
        let mut frame = Vec::new();
        input
            .take(MAX_PARTICIPANT_FRAME + 1)
            .read_until(b'\n', &mut frame)?;
        if frame.is_empty() {
            return Ok(None);
        }
        ensure!(
            frame.len() as u64 <= MAX_PARTICIPANT_FRAME && frame.ends_with(b"\n"),
            "invalid WSL handoff frame"
        );
        serde_json::from_slice(&frame)
            .map(Some)
            .context("decode WSL handoff frame")
    }

    fn send(output: &mut impl Write, reply: &Reply) -> Result<()> {
        let frame = serde_json::to_vec(reply)?;
        ensure!(
            (frame.len() as u64) < MAX_PARTICIPANT_FRAME,
            "WSL handoff reply exceeds frame limit"
        );
        output.write_all(&frame)?;
        output.write_all(b"\n")?;
        output.flush()?;
        Ok(())
    }
}
