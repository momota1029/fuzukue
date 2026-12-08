//! Shipping Windows adapter for the durable handoff coordinator.

mod lifecycle;
mod wsl;

use super::{
    execute, Host, Journal, JournalStore, Operation, Plan, Ready, Transaction, WslIdentity,
};
use crate::update_channel::{
    atomic_write, handoff::store::check_file, read_bytes, read_json, HandoffInstallation,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::{hash, Role},
    updater::{Acknowledgement, Handoff, Outcome},
};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const LEASE_TIMEOUT: Duration = Duration::from_secs(60);
const SHORTCUT: &str = "handoff-shortcut.lnk";

/// Accept one request for the owned installation and reconcile it with WSL.
pub fn run_windows(
    operation: Operation,
    root: &Path,
    input: impl Read,
    output: impl Write,
) -> Result<Outcome> {
    check_caller()?;
    let request = Handoff::read(input)?;
    let store = JournalStore::open(root)?;
    let offered = store.read()?.context("missing Windows handoff journal")?;
    ensure!(
        offered.plan.handoff == request,
        "handoff request does not match the journal"
    );
    ensure!(
        operation == Operation::Recover || operation == offered.plan.operation,
        "handoff command does not match the journal operation"
    );
    check_identity(root, &offered.plan)?;
    let updater = std::env::current_exe()?;
    check_file(&updater)?;
    let updater_hash = hash(&std::fs::read(updater)?);
    let plan = &offered.plan;
    ensure!(
        updater_hash == plan.before_updater_sha256
            || operation == Operation::Recover && updater_hash == plan.target_updater_sha256,
        "running executable disagrees with the handoff updater"
    );

    // A caller can still be shutting down. Recheck the journal and the signed
    // slots under the lease before letting either installation change.
    Acknowledgement::send(&request, output)?;
    let deadline = Instant::now() + LEASE_TIMEOUT;
    let installation = loop {
        if let Some(installation) = HandoffInstallation::try_lock(root)? {
            break installation;
        }
        ensure!(
            Instant::now() < deadline,
            "Windows installation lease is still held"
        );
        thread::sleep(Duration::from_millis(50));
    };
    let journal = store
        .read()?
        .context("Windows handoff journal disappeared")?;
    ensure!(
        journal == offered,
        "Windows handoff changed after acknowledgement"
    );
    check_identity(root, &journal.plan)?;
    let signed_channel = if journal.plan.operation == Operation::Apply {
        let path = root.join("handoff-channel.json");
        check_file(&path)?;
        Some(String::from_utf8(read_bytes(&path)?)?)
    } else {
        None
    };
    let envelope = signed_channel.as_deref().map(str::as_bytes);
    installation.check(&journal, Host::Windows, envelope)?;
    installation.check_updater(
        &journal.plan.windows.before[&Role::Server],
        &plan.before_updater_sha256,
    )?;
    installation.check_updater(
        &journal.plan.windows.target[&Role::Server],
        &plan.target_updater_sha256,
    )?;

    let mut transaction = WindowsTransaction {
        root: root.to_owned(),
        peer: wsl::Participant::start(&installation, &journal.plan, signed_channel.as_deref())?,
        installation,
        store,
        envelope,
        trial: None,
    };
    let resume = operation == Operation::Recover && journal.plan.operation != Operation::Recover;
    execute(&mut transaction, &request, resume)
}

fn check_caller() -> Result<()> {
    use windows_sys::Win32::System::{
        Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        Pipes::GetNamedPipeServerProcessId,
    };

    let creator = |standard_handle| -> Result<u32> {
        let mut pid = 0;
        // SAFETY: GetStdHandle borrows the pipe and pid is a writable output.
        let ok = unsafe { GetNamedPipeServerProcessId(GetStdHandle(standard_handle), &mut pid) };
        ensure!(
            ok != 0 && pid != 0,
            "handoff requires inherited request and receipt pipes"
        );
        Ok(pid)
    };
    let caller = creator(STD_INPUT_HANDLE)?;
    ensure!(
        caller != std::process::id() && caller == creator(STD_OUTPUT_HANDLE)?,
        "handoff pipes belong to different callers"
    );
    crate::windows::check_process_user(caller).context("verify handoff caller")
}

fn check_identity(root: &Path, plan: &Plan) -> Result<()> {
    let identity = root.join("handoff-install-id");
    check_file(&identity)?;
    ensure!(
        read_bytes(&identity)? == plan.install_id.as_bytes(),
        "Windows installation identity mismatch"
    );
    let wsl = root.join("handoff-wsl.json");
    check_file(&wsl)?;
    ensure!(
        read_json::<WslIdentity>(&wsl)? == plan.wsl_identity,
        "WSL identity disagrees with enrollment"
    );
    Ok(())
}

struct WindowsTransaction<'a> {
    trial: Option<lifecycle::Trial>,
    peer: wsl::Participant,
    installation: HandoffInstallation,
    root: PathBuf,
    store: JournalStore,
    envelope: Option<&'a [u8]>,
}

impl WindowsTransaction<'_> {
    fn shortcut(&self) -> Result<String> {
        let path = self.root.join(SHORTCUT);
        check_file(&path)?;
        Ok(hash(&read_bytes(&path)?))
    }
}

impl Transaction for WindowsTransaction<'_> {
    fn journal(&mut self, host: Host) -> Result<Option<Journal>> {
        match host {
            Host::Windows => self.store.read(),
            Host::Wsl => self.peer.journal(),
        }
    }

    fn write_journal(&mut self, host: Host, journal: &Journal) -> Result<()> {
        match host {
            Host::Windows => {
                self.installation.check(journal, host, self.envelope)?;
                self.store.write(journal)
            }
            Host::Wsl => self.peer.write_journal(journal),
        }
    }

    fn verify(&mut self, journal: &Journal, _: Option<&Journal>) -> Result<()> {
        self.installation
            .check(journal, Host::Windows, self.envelope)?;
        let actual = self.shortcut()?;
        ensure!(
            actual == journal.plan.shortcut.before_sha256
                || actual == journal.plan.shortcut.target_sha256,
            "shortcut changed outside the handoff"
        );
        Ok(())
    }

    fn verify_cohort(&mut self, plan: &Plan, target: bool) -> Result<()> {
        self.installation.check_cohort(&plan.windows, target)?;
        self.peer.check_cohort(target)?;
        let expected = if target {
            &plan.shortcut.target_sha256
        } else {
            &plan.shortcut.before_sha256
        };
        ensure!(
            self.shortcut()? == *expected,
            "shortcut does not select the complete cohort"
        );
        Ok(())
    }

    fn stop_trial(&mut self, _: &Plan) -> Result<()> {
        self.trial.take();
        self.peer.stop_trial()
    }

    fn switch(&mut self, host: Host, _: &Plan, target: bool) -> Result<()> {
        match host {
            Host::Windows => {
                let journal = self
                    .store
                    .read()?
                    .context("missing Windows switch intent")?;
                self.installation
                    .switch(&journal, host, self.envelope, target)
            }
            Host::Wsl => self.peer.switch(target),
        }
    }

    fn switch_shortcut(&mut self, plan: &Plan, target: bool) -> Result<()> {
        let (source, expected) = if target {
            ("handoff-shortcut.target.lnk", &plan.shortcut.target_sha256)
        } else {
            ("handoff-shortcut.before.lnk", &plan.shortcut.before_sha256)
        };
        let actual = self.shortcut()?;
        if actual == *expected {
            return Ok(());
        }
        ensure!(
            actual == plan.shortcut.before_sha256 || actual == plan.shortcut.target_sha256,
            "shortcut changed outside the handoff"
        );
        let source = self.root.join(source);
        check_file(&source)?;
        let replacement = read_bytes(&source)?;
        ensure!(
            hash(&replacement) == *expected,
            "staged shortcut digest changed"
        );
        atomic_write(&self.root.join(SHORTCUT), &replacement)
    }

    fn ready(&mut self, plan: &Plan, target: bool) -> Result<Ready> {
        let deadline = Instant::now() + lifecycle::STARTUP_TIMEOUT;
        self.peer.start_trial(&plan.handoff, target, deadline)?;
        let windows = if target {
            &plan.windows.target
        } else {
            &plan.windows.before
        };
        self.trial = Some(lifecycle::Trial::start(
            &self.root, plan, windows, deadline,
        )?);
        self.peer.check_trial(&plan.handoff, deadline)?;
        Ok(Ready {
            handoff: plan.handoff.clone(),
            install_id: plan.install_id.clone(),
            windows: windows.clone(),
            wsl: if target {
                &plan.wsl.target
            } else {
                &plan.wsl.before
            }
            .clone(),
        })
    }
}
