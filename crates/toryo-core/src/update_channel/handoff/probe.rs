//! Recover capability check for the previous updater before enabling opt-in.

use super::{identifier, store::check_file, Journal, JournalStore, Operation, Phase};
use crate::update_channel::{atomic_write, read_bytes, read_json, write_json, HandoffInstallation};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::hash,
    updater::{Acknowledgement, EXECUTABLE, MAX_HANDOFF_BYTES},
};
use std::{
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const ACK_TIMEOUT: Duration = Duration::from_secs(30);
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(180);
pub(in crate::update_channel) const NATIVE_OPT_IN: &str = "native-orchestration-v1.json";
pub(super) const INSTALL_ID: &str = "handoff-install-id";

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct NativeOptIn {
    install_id: String,
    recovery_updater_sha256: String,
}

pub(super) fn install_id(root: &Path) -> Result<String> {
    let path = root.join(INSTALL_ID);
    check_file(&path)?;
    let id = String::from_utf8(read_bytes(&path)?)?;
    ensure!(identifier(&id), "invalid handoff installation identity");
    Ok(id)
}

/// Check whether the installed previous updater completed the v1 recovery
/// probe when this installation opted in to native orchestration.
pub fn native_orchestration_enabled(root: &Path) -> Result<bool> {
    use super::store::check_installation_root;

    check_installation_root(root)?;
    let path = root.join(NATIVE_OPT_IN);
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("inspect native orchestration opt-in"),
        Ok(_) => check_file(&path)?,
    }
    let mark: NativeOptIn = read_json(&path)?;
    ensure!(
        mark.install_id == install_id(root)?
            && mark.recovery_updater_sha256.len() == 64
            && mark.recovery_updater_sha256.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "invalid native orchestration opt-in"
    );
    Ok(true)
}

/// Persist native opt-in while the verified previous updater is still leased.
pub fn enable_native_orchestration(
    root: &Path,
    feed: Option<&Path>,
    fixture_root: &Path,
) -> Result<()> {
    activate_recovery_opt_in(root, feed, fixture_root, |digest| {
        ensure!(
            JournalStore::open(root)?.read()?.is_none(),
            "installation already entered native handoff"
        );
        ensure!(
            !native_orchestration_enabled(root)?,
            "native orchestration is already enabled"
        );
        super::windows::initialize_shortcut(root)?;
        write_json(&root.join(NATIVE_OPT_IN), &NativeOptIn {
            install_id: install_id(root)?,
            recovery_updater_sha256: digest.to_owned(),
        })
    })
}

/// Verify a previous-slot updater using an isolated installation prepared for
/// a v1 recover request. The fixture must have its own Windows and WSL roots
/// and a fresh recover journal in the prepared phase. Success returns a
/// snapshot of the payload digest. Use `activate_recovery_opt_in` to enable
/// orchestration while the verified slot is still locked.
pub fn check_previous_recovery(
    install: &Path,
    feed: Option<&Path>,
    fixture_root: &Path,
) -> Result<String> {
    activate_recovery_opt_in(install, feed, fixture_root, |sha256| Ok(sha256.to_owned()))
}

/// Enable orchestration only after the previous-slot updater durably completes
/// an isolated v1 recover probe. The callback receives the verified updater
/// digest and runs under the same exclusive installation lease as the slot
/// verification. It must only persist the decision and must not reacquire
/// the installation lease or start another handoff.
pub fn activate_recovery_opt_in<T>(
    install: &Path,
    feed: Option<&Path>,
    fixture_root: &Path,
    activate: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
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
    let installation = HandoffInstallation::lock(install)?;
    let payload = installation.previous_updater(feed)?;
    let work = tempfile::tempdir_in(fixture_root)?;
    let updater = work.path().join(EXECUTABLE);
    atomic_write(&updater, &payload)?;
    run_probe(&updater, fixture_root, &store, &prepared)?;
    activate(&hash(&payload))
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
    let started = Instant::now();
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
                    Acknowledgement::check(&request, output)
                });
            let _ = send.send(result);
        });
        receive
            .recv_timeout((started + ACK_TIMEOUT).saturating_duration_since(Instant::now()))
            .context("waiting for v1 recover acknowledgement")??;

        wait_for_success(&mut child, started + RECOVERY_TIMEOUT)?;
        let final_record = store
            .read()?
            .context("updater omitted its durable recover outcome")?;
        ensure!(
            final_record.plan == prepared.plan
                && final_record.phase == Phase::Committed
                && final_record.ready.is_some(),
            "updater did not durably restore and boot the previous cohort"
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
