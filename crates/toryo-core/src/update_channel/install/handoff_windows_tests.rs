// The updater child and both installation roots are disposable Windows fixtures.
// The second NTFS root stands in for the WSL participant in these tests.
use super::*;
use crate::update_channel::handoff::{execute, JournalStore, Ready, Transaction};
use fuzukue_server_protocol::updater::{Acknowledgement, Outcome};
use std::{
    env,
    io::{self, Write},
    os::windows::process::CommandExt,
    process::Command,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const CHILD: &str =
    "update_channel::install::tests::handoff_state_tests::windows_tests::handoff_v1_updater_child";
const BEFORE_SHORTCUT: &[u8] = b"before fixture shortcut";
const TARGET_SHORTCUT: &[u8] = b"target fixture shortcut";

struct FixtureHost {
    root: PathBuf,
    installation: HandoffInstallation,
    store: JournalStore,
    envelope: Option<Vec<u8>>,
}

impl FixtureHost {
    fn open(root: PathBuf) -> Result<Self> {
        let installation = HandoffInstallation::lock(&root)?;
        let store = installation.journal_store()?;
        let envelope = fs::read(root.join("test-signed-channel.json"))
            .map(Some)
            .or_else(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Ok(None)
                } else {
                    Err(error)
                }
            })?;
        Ok(Self {
            root,
            installation,
            store,
            envelope,
        })
    }

    fn verify(&self, journal: &Journal) -> Result<()> {
        let install_id = fs::read_to_string(self.root.join("handoff-install-id"))?;
        ensure!(
            install_id == journal.plan.install_id,
            "fixture install identity mismatch"
        );
        self.installation
            .check(journal, Host::Windows, self.envelope.as_deref())
    }

    fn check_switch(&self, plan: &Plan, target: bool) -> Result<()> {
        self.installation.check_cohort(&plan.windows, target)
    }

    fn switch(&self, target: bool) -> Result<()> {
        let journal = self
            .store
            .read()?
            .context("missing fixture switch intent")?;
        self.installation
            .switch(&journal, Host::Windows, self.envelope.as_deref(), target)
    }

    fn boot(&self, request: &Handoff) -> Result<()> {
        let state = load(&self.root)?;
        let selected = &state.current[&Role::Server];
        let program = installed(&self.root, Role::Server, selected).join("fuzukue-server.exe");
        let output = Command::new(program)
            .args(["/D", "/C", "echo", &request.restart_nonce])
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        ensure!(
            output.status.success(),
            "selected fixture server could not start"
        );
        ensure!(
            String::from_utf8(output.stdout)?.trim() == request.restart_nonce,
            "selected fixture server returned different readiness"
        );
        Ok(())
    }
}

struct FixtureTransaction {
    windows: FixtureHost,
    peer: FixtureHost,
}

impl FixtureTransaction {
    fn host(&self, host: Host) -> &FixtureHost {
        match host {
            Host::Windows => &self.windows,
            Host::Wsl => &self.peer,
        }
    }

    fn shortcut(&self) -> PathBuf {
        self.windows.root.join("fixture-shortcut")
    }
}

impl Transaction for FixtureTransaction {
    fn journal(&mut self, host: Host) -> Result<Option<Journal>> {
        self.host(host).store.read()
    }

    fn write_journal(&mut self, host: Host, journal: &Journal) -> Result<()> {
        let local = self.host(host);
        local.verify(journal)?;
        local.store.write(journal)
    }

    fn verify(&mut self, journal: &Journal, peer: Option<&Journal>) -> Result<()> {
        self.windows.verify(journal)?;
        self.peer.verify(peer.unwrap_or(journal))
    }

    fn verify_cohort(&mut self, plan: &Plan, target: bool) -> Result<()> {
        self.windows.check_switch(plan, target)?;
        self.peer.check_switch(plan, target)?;
        let expected = if target {
            &plan.shortcut.target_sha256
        } else {
            &plan.shortcut.before_sha256
        };
        ensure!(
            hash(&fs::read(self.shortcut())?) == *expected,
            "unexpected fixture shortcut"
        );
        Ok(())
    }

    fn stop_trial(&mut self, _: &Plan) -> Result<()> {
        // boot waits for each fixture process to exit before returning.
        Ok(())
    }

    fn switch(&mut self, host: Host, _: &Plan, target: bool) -> Result<()> {
        self.host(host).switch(target)
    }

    fn switch_shortcut(&mut self, plan: &Plan, target: bool) -> Result<()> {
        let previous = hash(&fs::read(self.shortcut())?);
        ensure!(
            previous == plan.shortcut.before_sha256 || previous == plan.shortcut.target_sha256,
            "fixture shortcut was replaced unexpectedly"
        );
        let bytes = if target {
            TARGET_SHORTCUT
        } else {
            BEFORE_SHORTCUT
        };
        atomic_write(&self.shortcut(), bytes)
    }

    fn ready(&mut self, plan: &Plan, target: bool) -> Result<Ready> {
        self.verify_cohort(plan, target)?;
        self.windows.boot(&plan.handoff)?;
        self.peer.boot(&plan.handoff)?;
        Ok(Ready {
            handoff: plan.handoff.clone(),
            install_id: plan.install_id.clone(),
            windows: if target {
                &plan.windows.target
            } else {
                &plan.windows.before
            }
            .clone(),
            wsl: if target {
                &plan.wsl.target
            } else {
                &plan.wsl.before
            }
            .clone(),
        })
    }
}

#[test]
fn handoff_v1_updater_child() -> Result<()> {
    let Some(windows) = env::var_os("FUZUKUE_TEST_V1_WINDOWS_ROOT") else {
        return Ok(());
    };
    let peer = env::var_os("FUZUKUE_TEST_V1_PEER_ROOT").context("missing fixture peer")?;
    let resume = env::var("FUZUKUE_TEST_V1_RECOVER").as_deref() == Ok("1");
    let request = Handoff::read(io::stdin().lock())?;
    let mut transaction = FixtureTransaction {
        windows: FixtureHost::open(windows.into())?,
        peer: FixtureHost::open(peer.into())?,
    };
    let journal = transaction
        .windows
        .store
        .read()?
        .context("no fixture handoff")?;
    ensure!(
        journal.plan.handoff == request,
        "request does not match fixture journal"
    );
    transaction.windows.verify(&journal)?;
    // libtest owns stdout. Stderr is a separate anonymous pipe for the receipt.
    Acknowledgement::send(&request, io::stderr().lock())?;
    execute(&mut transaction, &request, resume)?;
    Ok(())
}

fn run_child(windows: &Path, peer: &Path, request: &Handoff, resume: bool) -> Result<()> {
    let mut child = Command::new(env::current_exe()?)
        .args(["--exact", CHILD, "--nocapture"])
        .env("FUZUKUE_TEST_V1_WINDOWS_ROOT", windows)
        .env("FUZUKUE_TEST_V1_PEER_ROOT", peer)
        .env("FUZUKUE_TEST_V1_RECOVER", if resume { "1" } else { "0" })
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("missing request pipe")?
        .write_all(&serde_json::to_vec(request)?)?;
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "fixture updater failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    Acknowledgement::check(request, output.stderr.as_slice())
}

fn native_handoff(operation: Operation, resume: bool) -> Result<()> {
    let system_root =
        PathBuf::from(env::var_os("SystemRoot").context("missing Windows SystemRoot")?);
    let fixture_server = fs::read(system_root.join("System32").join("cmd.exe"))?;
    let (windows, mut journal, _) = setup_with_fixture(
        operation,
        RollbackFixture::with_server(Some(&fixture_server))?,
    )?;
    let (peer, peer_journal, _) = setup_with_fixture(
        operation,
        RollbackFixture::with_server(Some(&fixture_server))?,
    )?;
    assert_eq!(journal.plan, peer_journal.plan);
    journal.plan.shortcut.before_sha256 = hash(BEFORE_SHORTCUT);
    journal.plan.shortcut.target_sha256 = hash(TARGET_SHORTCUT);
    for root in [&windows.root, &peer.root] {
        fs::write(root.join("handoff-install-id"), &journal.plan.install_id)?;
    }
    atomic_write(&windows.root.join("fixture-shortcut"), BEFORE_SHORTCUT)?;
    {
        let mut transaction = FixtureTransaction {
            windows: FixtureHost::open(windows.root.clone())?,
            peer: FixtureHost::open(peer.root.clone())?,
        };
        transaction.write_journal(Host::Windows, &journal)?;
        if resume {
            transaction.write_journal(Host::Wsl, &journal)?;
            journal.phase = Phase::Switching;
            transaction.write_journal(Host::Windows, &journal)?;
            transaction.write_journal(Host::Wsl, &journal)?;
            transaction.switch(Host::Wsl, &journal.plan, true)?;
            transaction.switch(Host::Windows, &journal.plan, true)?;
            transaction.switch_shortcut(&journal.plan, true)?;
            transaction.verify_cohort(&journal.plan, true)?;
        }
    }

    run_child(&windows.root, &peer.root, &journal.plan.handoff, resume)?;
    let windows = FixtureHost::open(windows.root.clone())?;
    let peer = FixtureHost::open(peer.root.clone())?;
    let final_record = windows
        .store
        .read()?
        .context("missing durable updater outcome")?;
    assert_eq!(peer.store.read()?.as_ref(), Some(&final_record));
    assert_eq!(final_record.plan, journal.plan);
    let record: serde_json::Value = read_json(&windows.root.join("handoff-v1.json"))?;
    let outcome: fuzukue_server_protocol::updater::HandoffResult =
        serde_json::from_value(record["result"].clone())?;
    assert!(outcome.matches(&journal.plan.handoff));
    assert_eq!(
        outcome.outcome,
        if resume {
            Outcome::RolledBack
        } else {
            Outcome::Committed
        }
    );
    assert_eq!(
        final_record.phase,
        if resume {
            Phase::RolledBack
        } else {
            Phase::Committed
        }
    );
    let state = load(&windows.root)?;
    let expected = if operation == Operation::Apply && !resume {
        HELD
    } else {
        PRIOR
    };
    assert!(state
        .current
        .values()
        .all(|version| version.revision == expected));
    assert!(state.transaction.is_none());
    assert_eq!(state.sequence, 5);
    assert_eq!(state.held.as_deref(), (expected == PRIOR).then_some(HELD));
    Ok(())
}

#[test]
fn handoff_v1_native_apply_launches_target() -> Result<()> {
    native_handoff(Operation::Apply, false)
}

#[test]
fn handoff_v1_native_revert_launches_previous() -> Result<()> {
    native_handoff(Operation::Revert, false)
}

#[test]
fn handoff_v1_native_recover_launches_previous_after_interruption() -> Result<()> {
    native_handoff(Operation::Apply, true)
}

#[test]
fn native_opt_in_is_scoped_to_install_identity_and_blocks_legacy_launch() -> Result<()> {
    use crate::update_channel::handoff::{native_orchestration_enabled, NATIVE_OPT_IN};

    let installation = RollbackFixture::new()?;
    let root = &installation.root;
    assert!(!native_orchestration_enabled(root)?);
    let id = "11111111111111111111111111111111";
    fs::write(root.join("handoff-install-id"), id)?;
    write_json(&root.join(NATIVE_OPT_IN), &serde_json::json!({
        "install_id": id,
        "recovery_updater_sha256": "a".repeat(64),
    }))?;
    assert!(native_orchestration_enabled(root)?);
    assert!(forbid_legacy_handoff(root).is_err());
    fs::write(root.join("handoff-install-id"), "22222222222222222222222222222222")?;
    assert!(native_orchestration_enabled(root).is_err());
    assert!(forbid_legacy_handoff(root).is_err());
    Ok(())
}

#[test]
#[ignore = "requires FUZUKUE_STAGE1_PREVIOUS_UPDATER pointing to a stage 1 Windows updater"]
fn handoff_opt_in_requires_previous_updater_with_v1_recover() -> Result<()> {
    use crate::update_channel::handoff::activate_recovery_opt_in;

    const STAGE1: &str = "3333333333333333333333333333333333333333";
    let stage1: PathBuf = env::var_os("FUZUKUE_STAGE1_PREVIOUS_UPDATER")
        .context("missing stage 1 updater")?
        .into();
    ensure!(
        stage1.is_absolute(),
        "stage 1 updater path must be absolute"
    );
    let payload = fs::read(stage1)?;
    let (probe, prepared, _) = setup(Operation::Recover)?;
    let store = JournalStore::open(&probe.root)?;
    store.write(&prepared)?;

    let installation = RollbackFixture::new()?;
    let activated = std::cell::Cell::new(false);
    let activate = |_: &str| {
        activated.set(true);
        Ok(())
    };
    let error =
        activate_recovery_opt_in(&installation.root, None, &probe.root, activate).unwrap_err();
    assert!(format!("{error:#}").contains("installation has no previous slot"));
    assert!(!activated.get());

    installation.write_release(STAGE1)?;
    add_windows_updater(&installation, STAGE1, &payload)?;
    installation.offer(STAGE1, 5, true)?;
    installation.apply_from_supervisor(5)?;
    installation.offer(PRIOR, 6, true)?;
    installation.apply_from_supervisor(6)?;
    assert_eq!(previous_updater(&installation.root, None)?, payload);

    let error =
        activate_recovery_opt_in(&installation.root, None, &probe.root, activate).unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("recover acknowledgement") || message.contains("write v1 recover request"),
        "{message}"
    );
    assert!(!activated.get());
    assert_eq!(store.read()?, Some(prepared));
    Ok(())
}
