use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn cohort(revision: &str, byte: &str) -> Cohort {
    let revision = revision.repeat(40);
    ORDER
        .into_iter()
        .map(|role| {
            (
                role,
                Version {
                    revision: revision.clone(),
                    digest: byte.repeat(64),
                    protocol: Protocol {
                        current: 1,
                        min: 1,
                        max: 1,
                    },
                },
            )
        })
        .collect()
}

fn plan(operation: Operation) -> Plan {
    let applying = operation == Operation::Apply;
    let target = cohort("b", "b");
    let slots = Slots {
        before: cohort("a", "a"),
        previous: (!applying).then(|| target.clone()),
        target,
        accepted: AcceptedRelease {
            sequence: if applying { 6 } else { 7 },
            revision: "a".repeat(40),
            digest: "a".repeat(64),
            held: None,
        },
    };
    Plan {
        handoff: Handoff {
            version: 1,
            transaction_id: "c".repeat(32),
            restart_nonce: "d".repeat(32),
        },
        install_id: "e".repeat(32),
        operation,
        channel: "dogfood".into(),
        sequence: 7,
        manifest_sha256: if applying { "b" } else { "a" }.repeat(64),
        windows: slots.clone(),
        wsl: slots,
        wsl_identity: WslIdentity {
            distribution: "Test".into(),
            uid: 1000,
            root: "/home/test/install".into(),
        },
        shortcut: Shortcut {
            before_sha256: "a".repeat(64),
            target_sha256: "b".repeat(64),
        },
        before_updater_sha256: "a".repeat(64),
        target_updater_sha256: "b".repeat(64),
    }
}

#[derive(Clone)]
struct Fixture {
    windows: Option<Journal>,
    wsl: Option<Journal>,
    windows_version: Cohort,
    wsl_version: Cohort,
    shortcut_at_target: bool,
    trial: Option<bool>,
    accepted_sequence: u64,
    held: bool,
    fail_target_ready: bool,
    fail_old_ready: bool,
    unreachable_wsl: bool,
    events: Vec<&'static str>,
    interrupt: Option<usize>,
}

struct Interrupted;

impl Fixture {
    fn new(plan: &Plan) -> Self {
        Self {
            windows: Some(Journal {
                plan: plan.clone(),
                phase: Phase::Prepared,
                ready: None,
            }),
            wsl: None,
            windows_version: plan.windows.before.clone(),
            wsl_version: plan.wsl.before.clone(),
            shortcut_at_target: false,
            trial: None,
            accepted_sequence: plan.sequence - 1,
            held: false,
            fail_target_ready: false,
            fail_old_ready: false,
            unreachable_wsl: false,
            events: Vec::new(),
            interrupt: None,
        }
    }

    fn boundary(&mut self, event: &'static str) {
        if self.interrupt == Some(self.events.len()) {
            std::panic::panic_any(Interrupted);
        }
        self.events.push(event);
    }

    fn run(&mut self, plan: &Plan, resume: bool) -> Result<Outcome> {
        execute(self, &plan.handoff, resume)
    }

    fn crash_at(&mut self, plan: &Plan, resume: bool, event: usize) {
        self.events.clear();
        self.interrupt = Some(event);
        let stopped = catch_unwind(AssertUnwindSafe(|| self.run(plan, resume)));
        match stopped {
            Err(error) if error.is::<Interrupted>() => {}
            _ => panic!("expected simulated process exit at {event}"),
        }
        self.interrupt = None;
    }

    fn assert_terminal(&mut self, plan: &Plan, outcome: Outcome) {
        self.verify_cohort(plan, outcome == Outcome::Committed)
            .unwrap();
        assert_eq!(self.windows, self.wsl);
        assert_eq!(self.run(plan, true).unwrap(), outcome);
        if self.accepted_sequence == plan.sequence && outcome == Outcome::RolledBack {
            assert!(self.held);
        }
    }
}

impl Transaction for Fixture {
    fn journal(&mut self, host: Host) -> Result<Option<Journal>> {
        Ok(match host {
            Host::Windows => self.windows.clone(),
            Host::Wsl => {
                ensure!(!self.unreachable_wsl, "WSL unreachable");
                self.wsl.clone()
            }
        })
    }

    fn write_journal(&mut self, host: Host, journal: &Journal) -> Result<()> {
        self.boundary("before journal");
        match host {
            Host::Windows => self.windows = Some(journal.clone()),
            Host::Wsl => self.wsl = Some(journal.clone()),
        }
        self.boundary("after journal");
        Ok(())
    }

    fn verify(&mut self, _: &Journal, _: Option<&Journal>) -> Result<()> {
        Ok(())
    }

    fn verify_cohort(&mut self, plan: &Plan, target: bool) -> Result<()> {
        let selected = |slots: &Slots| {
            if target {
                slots.target.clone()
            } else {
                slots.before.clone()
            }
        };
        ensure!(
            self.windows_version == selected(&plan.windows),
            "wrong Windows cohort"
        );
        ensure!(self.wsl_version == selected(&plan.wsl), "wrong WSL cohort");
        ensure!(self.shortcut_at_target == target, "wrong shortcut");
        Ok(())
    }

    fn stop_trial(&mut self, _: &Plan) -> Result<()> {
        self.boundary("before stopping");
        self.trial = None;
        self.boundary("after stopping");
        Ok(())
    }

    fn switch(&mut self, host: Host, plan: &Plan, target: bool) -> Result<()> {
        assert!(self.trial.is_none());
        let (slots, mut order) = match host {
            Host::Windows => (&plan.windows, ORDER),
            Host::Wsl => (&plan.wsl, ORDER),
        };
        let selection = if target { &slots.target } else { &slots.before };
        if target {
            self.boundary("before accepting sequence");
            self.accepted_sequence = plan.sequence;
            self.boundary("after accepting sequence");
        } else {
            order.reverse();
        }
        for role in order {
            self.boundary("before role pointer");
            match host {
                Host::Windows => &mut self.windows_version,
                Host::Wsl => &mut self.wsl_version,
            }
            .insert(role, selection[&role].clone());
            self.boundary("after role pointer");
        }
        if !target && self.accepted_sequence == plan.sequence {
            self.boundary("before marking held");
            self.held = true;
            self.boundary("after marking held");
        }
        Ok(())
    }

    fn switch_shortcut(&mut self, _: &Plan, target: bool) -> Result<()> {
        self.boundary("before shortcut");
        self.shortcut_at_target = target;
        self.boundary("after shortcut");
        Ok(())
    }

    fn ready(&mut self, plan: &Plan, target: bool) -> Result<Ready> {
        self.verify_cohort(plan, target)?;
        self.boundary("before trial start");
        self.trial = Some(target);
        self.boundary("after trial start");
        ensure!(
            !(target && self.fail_target_ready || !target && self.fail_old_ready),
            "ready timed out"
        );
        self.boundary("before ready reply");
        let ready = Ready {
            handoff: plan.handoff.clone(),
            install_id: plan.install_id.clone(),
            windows: self.windows_version.clone(),
            wsl: self.wsl_version.clone(),
        };
        self.boundary("after ready reply");
        Ok(ready)
    }
}

#[test]
fn handoff_crash_matrix() {
    for operation in [Operation::Apply, Operation::Revert, Operation::Recover] {
        let plan = plan(operation);
        for fail_target_ready in [false, true] {
            let mut initial = Fixture::new(&plan);
            initial.fail_target_ready = fail_target_ready;
            let mut uninterrupted = initial.clone();
            let result = uninterrupted.run(&plan, false).unwrap();
            assert_eq!(
                result,
                if fail_target_ready {
                    Outcome::RolledBack
                } else {
                    Outcome::Committed
                }
            );
            let events = uninterrupted.events.len();
            uninterrupted.assert_terminal(&plan, result);
            for event in 0..events {
                let mut interrupted = initial.clone();
                interrupted.crash_at(&plan, false, event);
                let committed = matches!(
                    interrupted.windows.as_ref().unwrap().phase,
                    Phase::CommitIntent | Phase::Committed
                );
                let expected = if committed {
                    Outcome::Committed
                } else {
                    Outcome::RolledBack
                };

                let mut resumed = interrupted.clone();
                resumed.events.clear();
                assert_eq!(resumed.run(&plan, true).unwrap(), expected);
                let recovery_events = resumed.events.len();
                resumed.assert_terminal(&plan, expected);
                for recovery_event in 0..recovery_events {
                    let mut interrupted_again = interrupted.clone();
                    interrupted_again.crash_at(&plan, true, recovery_event);
                    assert_eq!(interrupted_again.run(&plan, true).unwrap(), expected);
                    interrupted_again.assert_terminal(&plan, expected);
                }
            }
        }
    }
}

#[test]
fn handoff_unreachable_or_conflicting_peer_halts_without_mutation() {
    let plan = plan(Operation::Apply);
    let mut fixture = Fixture::new(&plan);
    fixture.unreachable_wsl = true;
    assert!(fixture.run(&plan, true).is_err());
    assert!(fixture.events.is_empty());
    fixture.unreachable_wsl = false;
    fixture.wsl = fixture.windows.clone();
    fixture.wsl.as_mut().unwrap().plan.handoff.restart_nonce = "f".repeat(32);
    assert!(fixture.run(&plan, true).is_err());
    assert!(fixture.events.is_empty());
}

#[test]
fn handoff_commit_intent_with_unverified_state_never_rolls_back() {
    let plan = plan(Operation::Apply);
    let mut fixture = Fixture::new(&plan);
    assert_eq!(fixture.run(&plan, false).unwrap(), Outcome::Committed);
    fixture.windows.as_mut().unwrap().phase = Phase::CommitIntent;
    fixture.windows_version = plan.windows.before.clone();
    fixture.events.clear();
    assert!(fixture.run(&plan, true).is_err());
    assert!(fixture.events.is_empty());
}

#[test]
fn handoff_rollback_timeout_remains_recoverable() {
    let plan = plan(Operation::Apply);
    let mut fixture = Fixture::new(&plan);
    fixture.fail_target_ready = true;
    fixture.fail_old_ready = true;
    assert!(fixture.run(&plan, false).is_err());
    assert_eq!(
        fixture.windows.as_ref().unwrap().phase,
        Phase::RollbackIntent
    );
    assert_eq!(fixture.wsl.as_ref().unwrap().phase, Phase::RollbackIntent);
    fixture.fail_old_ready = false;
    assert_eq!(fixture.run(&plan, true).unwrap(), Outcome::RolledBack);
}

fn record_sequence(operation: Operation, phases: &[Phase]) -> Vec<Journal> {
    let plan = plan(operation);
    phases
        .iter()
        .map(|&phase| {
            let ready = match phase {
                Phase::CommitIntent | Phase::Committed | Phase::RolledBack => {
                    let target = phase != Phase::RolledBack;
                    let cohort = |slots: &Slots| {
                        if target {
                            slots.target.clone()
                        } else {
                            slots.before.clone()
                        }
                    };
                    Some(Ready {
                        handoff: plan.handoff.clone(),
                        install_id: plan.install_id.clone(),
                        windows: cohort(&plan.windows),
                        wsl: cohort(&plan.wsl),
                    })
                }
                _ => None,
            };
            Journal {
                plan: plan.clone(),
                phase,
                ready,
            }
        })
        .collect()
}

#[test]
fn handoff_durable_record_child() -> Result<()> {
    use crate::update_channel::state_write_interrupt::CUT;

    let Some(root) = std::env::var_os("FUZUKUE_HANDOFF_TEST_INSTALL") else {
        return Ok(());
    };
    let sequence: Vec<Journal> =
        serde_json::from_str(&std::env::var("FUZUKUE_HANDOFF_TEST_JOURNALS")?)?;
    let boundary = std::env::var("FUZUKUE_HANDOFF_TEST_BOUNDARY")?.parse()?;
    let after = std::env::var("FUZUKUE_HANDOFF_TEST_AFTER")? == "1";
    let store = JournalStore::open(std::path::Path::new(&root))?;
    CUT.set(Some((boundary, after)));
    for journal in &sequence {
        store.write(journal)?;
    }
    panic!("child did not reach the injected durable boundary");
}

#[test]
fn handoff_durable_record_survives_process_exit() -> Result<()> {
    use crate::update_channel::state_write_interrupt::EXIT_CODE;
    use std::process::{Command, Stdio};
    use Phase::*;

    for (operation, phases) in [
        (
            Operation::Apply,
            &[Prepared, Switching, CommitIntent, Committed][..],
        ),
        (
            Operation::Revert,
            &[Prepared, Switching, RollbackIntent, RolledBack][..],
        ),
        (Operation::Recover, &[Prepared, AbortIntent, Aborted][..]),
    ] {
        let sequence = record_sequence(operation, phases);
        for (boundary, _) in sequence.iter().enumerate() {
            for after in [false, true] {
                let root = tempfile::tempdir()?;
                #[cfg(unix)]
                std::fs::set_permissions(
                    root.path(),
                    std::os::unix::fs::PermissionsExt::from_mode(0o700),
                )?;
                let store = JournalStore::open(root.path())?;
                let status = Command::new(std::env::current_exe()?)
                    .args([
                        "--exact",
                        "update_channel::handoff::tests::handoff_durable_record_child",
                    ])
                    .env("FUZUKUE_HANDOFF_TEST_INSTALL", root.path())
                    .env(
                        "FUZUKUE_HANDOFF_TEST_JOURNALS",
                        serde_json::to_string(&sequence)?,
                    )
                    .env("FUZUKUE_HANDOFF_TEST_BOUNDARY", boundary.to_string())
                    .env("FUZUKUE_HANDOFF_TEST_AFTER", if after { "1" } else { "0" })
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status()?;
                assert_eq!(
                    status.code(),
                    Some(EXIT_CODE),
                    "{operation:?} boundary {boundary} after={after}"
                );
                let expected = if after {
                    Some(&sequence[boundary])
                } else {
                    boundary.checked_sub(1).map(|index| &sequence[index])
                };
                assert_eq!(store.read()?.as_ref(), expected);
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires FUZUKUE_STAGE1_PREVIOUS_UPDATER pointing to a stage 1 Windows updater"]
fn handoff_recover_probe_rejects_version_only_updater() -> Result<()> {
    use std::{path::PathBuf, process::Command};

    let updater = std::env::var_os("FUZUKUE_STAGE1_PREVIOUS_UPDATER")
        .map(PathBuf::from)
        .context("missing stage 1 updater for gate test")?;
    assert!(updater.is_absolute());
    let version = Command::new(&updater).arg("--handoff-version").output()?;
    assert!(version.status.success());
    assert_eq!(String::from_utf8(version.stdout)?.trim(), "1");

    let root = tempfile::tempdir()?;
    let journal = Journal {
        plan: plan(Operation::Recover),
        phase: Phase::Prepared,
        ready: None,
    };
    let store = JournalStore::open(root.path())?;
    store.write(&journal)?;
    let error = super::probe::run_probe(&updater, root.path(), &store, &journal).unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("recover acknowledgement") || message.contains("write v1 recover request"),
        "{message}"
    );
    assert_eq!(store.read()?, Some(journal));
    Ok(())
}
