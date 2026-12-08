//! Recover capability check for the previous updater before enabling opt-in.

use super::{Journal, JournalStore, Operation, Phase};
use crate::update_channel::{atomic_write, previous_updater};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::hash,
    updater::{Handoff, EXECUTABLE, MAX_HANDOFF_BYTES},
};
use serde::Deserialize;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const PROBE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledgement {
    version: u32,
    transaction_id: String,
}

impl Acknowledgement {
    fn read(input: impl Read, request: &Handoff) -> Result<()> {
        let mut line = Vec::new();
        BufReader::new(input.take((MAX_HANDOFF_BYTES + 1) as u64)).read_until(b'\n', &mut line)?;
        ensure!(
            !line.is_empty() && line.len() <= MAX_HANDOFF_BYTES,
            "updater did not return a bounded recover acknowledgement"
        );
        let ack: Self = serde_json::from_slice(&line).context("invalid updater acknowledgement")?;
        ensure!(
            ack.version == request.version && ack.transaction_id == request.transaction_id,
            "updater acknowledged a different handoff"
        );
        Ok(())
    }
}

/// Verify a previous-slot updater using an isolated installation prepared for
/// a v1 recover request. The fixture must have its own Windows and WSL roots
/// and a fresh recover journal in the prepared phase. Success returns the
/// payload digest. The caller must bind its opt-in decision to that same
/// previous slot under the installation lock.
pub fn check_previous_recovery(
    install: &Path,
    feed: Option<&Path>,
    fixture_root: &Path,
) -> Result<String> {
    let store = JournalStore::open(fixture_root)?;
    let fixture = fs::canonicalize(fixture_root)?;
    let install_root = fs::canonicalize(install)?;
    ensure!(
        !fixture.starts_with(&install_root) && !install_root.starts_with(&fixture),
        "recover probe requires an isolated installation"
    );
    let prepared = store
        .read()?
        .context("recover probe has no prepared journal")?;
    ensure!(
        prepared.plan.operation == Operation::Recover && prepared.phase == Phase::Prepared,
        "recover probe requires a fresh recover journal"
    );
    let payload = previous_updater(install, feed)?;
    let work = tempfile::tempdir_in(fixture_root)?;
    let updater = work.path().join(EXECUTABLE);
    atomic_write(&updater, &payload)?;
    run_probe(&updater, fixture_root, &store, &prepared)?;
    Ok(hash(&payload))
}

pub(super) fn run_probe(
    updater: &Path,
    root: &Path,
    store: &JournalStore,
    prepared: &Journal,
) -> Result<()> {
    let request = prepared.plan.handoff.clone();
    ensure!(request.is_valid(), "invalid recover probe handoff");
    let bytes = serde_json::to_vec(&request)?;
    ensure!(
        bytes.len() <= MAX_HANDOFF_BYTES,
        "oversized recover probe handoff"
    );
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut child = Command::new(updater)
        .arg("--recover")
        .arg("--install-root")
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start previous updater for v1 recover")?;

    let result = (|| {
        let mut input = child.stdin.take().context("missing updater stdin")?;
        let output = child.stdout.take().context("missing updater stdout")?;
        let (send, receive) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let result = input
                .write_all(&bytes)
                .context("write v1 recover request")
                .and_then(|()| {
                    drop(input);
                    Acknowledgement::read(output, &request)
                });
            let _ = send.send(result);
        });
        receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("waiting for v1 recover acknowledgement")??;

        wait_for_success(&mut child, deadline)?;
        let final_record = store
            .read()?
            .context("updater omitted its durable recover outcome")?;
        ensure!(
            final_record.plan == prepared.plan && final_record.phase == Phase::Aborted,
            "updater did not durably abort the unchanged recover probe"
        );
        Ok(())
    })();

    if result.is_err() && matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn wait_for_success(child: &mut Child, deadline: Instant) -> Result<()> {
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "previous updater rejected v1 recover: {status}"
            );
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "previous updater did not finish v1 recover"
        );
        thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_probe_checks_acknowledgement_size_and_identity() -> Result<()> {
        let request = Handoff {
            version: 1,
            transaction_id: "a".repeat(32),
            restart_nonce: "b".repeat(32),
        };
        let ack = serde_json::json!({"version": 1, "transaction_id": request.transaction_id});
        let matching = serde_json::to_vec(&ack)?;
        Acknowledgement::read(matching.as_slice(), &request)?;
        let foreign = serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "transaction_id": request.restart_nonce,
        }))?;
        assert!(Acknowledgement::read(foreign.as_slice(), &request).is_err());
        let mut oversized = matching;
        oversized.resize(MAX_HANDOFF_BYTES + 1, b' ');
        assert!(Acknowledgement::read(oversized.as_slice(), &request).is_err());
        assert!(Acknowledgement::read(&b"1\n"[..], &request).is_err());
        Ok(())
    }
}
