//! Windows-coordinated handoff. Both backends hold their installation locks
//! during reconciliation and independently verify artifacts and state.

pub mod participant;
#[cfg(target_os = "linux")]
pub(super) mod linux_worker;
#[cfg(target_os = "linux")]
pub(super) use participant::linux::serve as serve_participant;
#[cfg(all(test, target_os = "linux"))]
pub(super) use participant::linux::session as participant_session;
#[cfg(windows)]
mod probe;
pub(super) mod store;
#[cfg(windows)]
pub use probe::{
    activate_recovery_opt_in, check_previous_recovery, enable_native_orchestration,
    native_orchestration_enabled,
};
#[cfg(windows)]
pub(super) use probe::NATIVE_OPT_IN;
pub use store::JournalStore;

impl Phase {
    /// The coordinator and participant have finished deciding this handoff.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Committed | Self::RolledBack | Self::Aborted)
    }
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{
    enrollment_fingerprint, initialize_native, install_start_menu, migrate_native, run_windows,
    NativeClient, NativeRuntime, NativeWorkers,
};

use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::{Protocol, Role, ORDER},
    updater::{Handoff, Outcome},
};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Apply,
    Revert,
    Recover,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    Windows,
    Wsl,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    pub revision: String,
    pub digest: String,
    #[serde(deserialize_with = "read_protocol")]
    pub protocol: Protocol,
}

pub type Cohort = BTreeMap<Role, Version>;

fn read_protocol<'de, D: Deserializer<'de>>(input: D) -> Result<Protocol, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireProtocol {
        current: u32,
        min: u32,
        max: u32,
    }

    let WireProtocol { current, min, max } = WireProtocol::deserialize(input)?;
    Ok(Protocol { current, min, max })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCohort {
    toryo: Version,
    server: Version,
    client: Version,
}

impl From<WireCohort> for Cohort {
    fn from(roles: WireCohort) -> Self {
        BTreeMap::from([
            (Role::Toryo, roles.toryo),
            (Role::Server, roles.server),
            (Role::Client, roles.client),
        ])
    }
}

fn read_cohort<'de, D: Deserializer<'de>>(input: D) -> Result<Cohort, D::Error> {
    WireCohort::deserialize(input).map(Into::into)
}

fn read_optional_cohort<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Cohort>, D::Error> {
    Option::<WireCohort>::deserialize(input).map(|cohort| cohort.map(Into::into))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptedRelease {
    pub sequence: u64,
    pub revision: String,
    pub digest: String,
    pub held: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Slots {
    #[serde(deserialize_with = "read_cohort")]
    pub before: Cohort,
    #[serde(deserialize_with = "read_cohort")]
    pub target: Cohort,
    #[serde(deserialize_with = "read_optional_cohort")]
    pub previous: Option<Cohort>,
    pub accepted: AcceptedRelease,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WslIdentity {
    pub distribution: String,
    pub uid: u32,
    pub root: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub before_sha256: String,
    pub target_sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub handoff: Handoff,
    pub install_id: String,
    pub operation: Operation,
    pub channel: String,
    pub sequence: u64,
    pub manifest_sha256: String,
    pub windows: Slots,
    pub wsl: Slots,
    pub wsl_identity: WslIdentity,
    pub shortcut: Shortcut,
    pub before_updater_sha256: String,
    pub target_updater_sha256: String,
}

impl Plan {
    pub(super) fn validate(&self) -> Result<()> {
        use fuzukue_server_protocol::signed_update::revision;

        ensure!(self.handoff.is_valid(), "invalid handoff identifiers");
        ensure!(
            identifier(&self.install_id)
                && self.handoff.transaction_id != self.handoff.restart_nonce,
            "invalid install identity or reused nonce"
        );
        ensure!(
            matches!(self.channel.as_str(), "dogfood" | "stable"),
            "invalid channel"
        );
        ensure!(self.sequence > 0, "missing accepted sequence");
        for digest in [
            &self.manifest_sha256,
            &self.shortcut.before_sha256,
            &self.shortcut.target_sha256,
            &self.before_updater_sha256,
            &self.target_updater_sha256,
        ] {
            ensure!(hex(digest, 64), "invalid SHA-256");
        }
        ensure!(
            !self.wsl_identity.distribution.is_empty()
                && !self.wsl_identity.distribution.starts_with('-')
                && !self.wsl_identity.distribution.chars().any(char::is_control)
                && self.wsl_identity.root.starts_with('/')
                && self.wsl_identity.root[1..].split('/').all(|part| {
                    !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control)
                }),
            "invalid WSL identity"
        );
        for slots in [&self.windows, &self.wsl] {
            let accepted = &slots.accepted;
            revision(&accepted.revision)?;
            if let Some(held) = &accepted.held {
                revision(held)?;
            }
            ensure!(
                accepted.sequence > 0 && hex(&accepted.digest, 64),
                "invalid accepted release"
            );
            match self.operation {
                Operation::Apply => {
                    let version = slots
                        .target
                        .get(&Role::Server)
                        .context("missing target server")?;
                    ensure!(
                        self.sequence >= accepted.sequence
                            && version.digest == self.manifest_sha256
                            && slots.target.values().all(|role| role == version),
                        "apply target does not match one selected release"
                    );
                    if self.sequence == accepted.sequence {
                        ensure!(
                            version.revision == accepted.revision
                                && version.digest == accepted.digest,
                            "apply changed the accepted release without advancing its sequence"
                        );
                    }
                    if accepted.held.as_ref() == Some(&version.revision) {
                        ensure!(
                            self.sequence > accepted.sequence && version.digest == accepted.digest,
                            "a held revision requires the same contents at a higher sequence"
                        );
                    }
                }
                Operation::Revert | Operation::Recover => ensure!(
                    self.sequence == accepted.sequence
                        && self.manifest_sha256 == accepted.digest
                        && slots.previous.as_ref() == Some(&slots.target),
                    "recovery target is not the accepted previous slot"
                ),
            }
            for cohort in [&slots.before, &slots.target]
                .into_iter()
                .chain(slots.previous.iter())
            {
                ensure!(cohort.len() == ORDER.len(), "incomplete component cohort");
                for role in ORDER {
                    let version = cohort.get(&role).context("missing component")?;
                    revision(&version.revision)?;
                    ensure!(
                        hex(&version.digest, 64) && version.protocol.valid(),
                        "invalid component digest or protocol"
                    );
                }
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(super) fn valid_install_id(value: &str) -> bool {
    identifier(value)
}

fn identifier(value: &str) -> bool {
    hex(value, 32)
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Prepared,
    Switching,
    CommitIntent,
    Committed,
    AbortIntent,
    Aborted,
    RollbackIntent,
    RolledBack,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ready {
    pub handoff: Handoff,
    pub install_id: String,
    #[serde(deserialize_with = "read_cohort")]
    pub windows: Cohort,
    #[serde(deserialize_with = "read_cohort")]
    pub wsl: Cohort,
}

impl Ready {
    fn check(&self, plan: &Plan, target: bool) -> Result<()> {
        let (windows, wsl) = if target {
            (&plan.windows.target, &plan.wsl.target)
        } else {
            (&plan.windows.before, &plan.wsl.before)
        };
        ensure!(
            self.handoff == plan.handoff
                && self.install_id == plan.install_id
                && &self.windows == windows
                && &self.wsl == wsl,
            "readiness belongs to a different installation, handoff, or cohort"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub plan: Plan,
    pub phase: Phase,
    pub ready: Option<Ready>,
}

impl Journal {
    fn validate(&self) -> Result<()> {
        self.plan.validate()?;
        match self.phase {
            Phase::CommitIntent | Phase::Committed => self
                .ready
                .as_ref()
                .context("missing target readiness")?
                .check(&self.plan, true),
            Phase::RolledBack => self
                .ready
                .as_ref()
                .context("missing rollback readiness")?
                .check(&self.plan, false),
            _ => {
                ensure!(
                    self.ready.is_none(),
                    "unexpected readiness in handoff journal"
                );
                Ok(())
            }
        }
    }

    fn next(&self, phase: Phase, ready: Option<Ready>) -> Self {
        Self {
            plan: self.plan.clone(),
            phase,
            ready,
        }
    }
}

/// All writes must be durable on return. A read error means that a peer's
/// state is unknown. An absent record is distinct from an unreachable peer.
pub trait Transaction {
    fn journal(&mut self, host: Host) -> Result<Option<Journal>>;
    fn write_journal(&mut self, host: Host, journal: &Journal) -> Result<()>;

    /// Verify install identity, signatures, cohorts and the reachable schema 1
    /// state under both locks, before any phase is advanced.
    fn verify(&mut self, windows: &Journal, wsl: Option<&Journal>) -> Result<()>;

    /// Check both actual installations and the shortcut at a complete cohort.
    fn verify_cohort(&mut self, plan: &Plan, target: bool) -> Result<()>;

    /// Stop any managed trial before changing state. Check all leases.
    fn stop_trial(&mut self, plan: &Plan) -> Result<()>;

    /// Reconcile the local schema 1 journal and complete the switch. Callers
    /// may replay this effect after losing the reply. Apply preserves the
    /// before slot, and rollback preserves any accepted channel high-water mark.
    fn switch(&mut self, host: Host, plan: &Plan, target: bool) -> Result<()>;

    /// Reconcile the shortcut under its recorded before/target hash.
    fn switch_shortcut(&mut self, plan: &Plan, target: bool) -> Result<()>;

    /// Start the selected cohort and wait for authenticated nonce-bound
    /// readiness from both workers and the client.
    fn ready(&mut self, plan: &Plan, target: bool) -> Result<Ready>;
}

/// Execute a newly acknowledged request, or reconcile a previously
/// acknowledged request after an interruption.
pub fn execute(
    transaction: &mut impl Transaction,
    request: &Handoff,
    resume: bool,
) -> Result<Outcome> {
    use Host::{Windows, Wsl};
    use Phase::*;

    ensure!(request.is_valid(), "invalid handoff");
    let journal = transaction
        .journal(Windows)?
        .context("missing Windows journal")?;
    let peer = transaction.journal(Wsl)?;
    journal.validate()?;
    ensure!(
        journal.plan.handoff == *request,
        "request does not match the journal"
    );
    if let Some(peer) = &peer {
        peer.validate()?;
        ensure!(peer.plan == journal.plan, "Windows and WSL handoffs differ");
    }
    check_phases(&journal, peer.as_ref())?;
    transaction.verify(&journal, peer.as_ref())?;

    match journal.phase {
        Prepared if resume => {
            transaction.verify_cohort(&journal.plan, false)?;
            let intent = journal.next(AbortIntent, None);
            transaction.write_journal(Windows, &intent)?;
            abort(transaction, &intent)
        }
        Prepared => {
            transaction.verify_cohort(&journal.plan, false)?;
            if peer.is_none() {
                transaction.write_journal(Wsl, &journal)?;
            }
            let switching = journal.next(Switching, None);
            transaction.write_journal(Windows, &switching)?;
            transaction.write_journal(Wsl, &switching)?;
            attempt(transaction, &switching)
        }
        Switching | RollbackIntent => {
            let intent = journal.next(RollbackIntent, None);
            if journal.phase == Switching {
                transaction.write_journal(Windows, &intent)?;
            }
            rollback(transaction, &intent, peer.as_ref())
        }
        AbortIntent => abort(transaction, &journal),
        CommitIntent => commit(transaction, &journal, peer.as_ref()),
        Committed | Aborted | RolledBack => {
            transaction.verify_cohort(&journal.plan, journal.phase == Committed)?;
            Ok(if journal.phase == Committed {
                Outcome::Committed
            } else {
                Outcome::RolledBack
            })
        }
    }
}

fn check_phases(journal: &Journal, peer: Option<&Journal>) -> Result<()> {
    use Phase::*;

    let peer_phase = peer.map(|peer| peer.phase);
    let valid = match (journal.phase, peer_phase) {
        (Prepared, None | Some(Prepared)) => true,
        (Switching, Some(Prepared | Switching)) => true,
        (CommitIntent, Some(Switching)) => true,
        (CommitIntent, Some(CommitIntent | Committed)) | (Committed, Some(Committed)) => {
            peer.is_some_and(|peer| peer.ready == journal.ready)
        }
        (AbortIntent, None | Some(Prepared | Aborted)) | (Aborted, Some(Aborted)) => true,
        (RollbackIntent, Some(Prepared | Switching | RollbackIntent | RolledBack)) => true,
        (RolledBack, Some(RolledBack)) => peer.is_some_and(|peer| peer.ready == journal.ready),
        _ => false,
    };
    ensure!(
        valid,
        "Windows and WSL journals disagree on the transaction decision"
    );
    Ok(())
}

fn attempt(transaction: &mut impl Transaction, journal: &Journal) -> Result<Outcome> {
    let plan = &journal.plan;
    transaction.stop_trial(plan)?;
    // A lost switch acknowledgement is reconciled on the next invocation.
    transaction.switch(Host::Wsl, plan, true)?;
    transaction.switch(Host::Windows, plan, true)?;
    transaction.switch_shortcut(plan, true)?;
    transaction.verify_cohort(plan, true)?;
    let ready = match transaction.ready(plan, true).and_then(|ready| {
        ready.check(plan, true)?;
        Ok(ready)
    }) {
        Ok(ready) => ready,
        Err(error) => {
            let intent = journal.next(Phase::RollbackIntent, None);
            transaction.write_journal(Host::Windows, &intent)?;
            return rollback(transaction, &intent, Some(journal))
                .with_context(|| format!("target readiness failed: {error:#}"));
        }
    };
    let intent = journal.next(Phase::CommitIntent, Some(ready));
    transaction.write_journal(Host::Windows, &intent)?;
    commit(transaction, &intent, Some(journal))
}

fn commit(
    transaction: &mut impl Transaction,
    journal: &Journal,
    peer: Option<&Journal>,
) -> Result<Outcome> {
    transaction.verify_cohort(&journal.plan, true)?;
    let peer = peer.context("missing WSL commit journal")?;
    if peer.phase != Phase::Committed {
        if peer.phase != Phase::CommitIntent {
            transaction.write_journal(Host::Wsl, journal)?;
        }
        let finished = journal.next(Phase::Committed, journal.ready.clone());
        transaction.write_journal(Host::Wsl, &finished)?;
    }
    let finished = journal.next(Phase::Committed, journal.ready.clone());
    transaction.write_journal(Host::Windows, &finished)?;
    Ok(Outcome::Committed)
}

fn abort(transaction: &mut impl Transaction, journal: &Journal) -> Result<Outcome> {
    transaction.verify_cohort(&journal.plan, false)?;
    let finished = journal.next(Phase::Aborted, None);
    transaction.write_journal(Host::Wsl, &finished)?;
    transaction.write_journal(Host::Windows, &finished)?;
    Ok(Outcome::RolledBack)
}

fn rollback(
    transaction: &mut impl Transaction,
    journal: &Journal,
    peer: Option<&Journal>,
) -> Result<Outcome> {
    let plan = &journal.plan;
    let peer = peer.context("missing WSL rollback journal")?;
    if peer.phase == Phase::RolledBack {
        transaction.verify_cohort(plan, false)?;
        transaction.write_journal(Host::Windows, peer)?;
        return Ok(Outcome::RolledBack);
    }
    if peer.phase != Phase::RollbackIntent {
        transaction.write_journal(Host::Wsl, journal)?;
    }
    transaction.stop_trial(plan)?;
    transaction.switch(Host::Wsl, plan, false)?;
    transaction.switch(Host::Windows, plan, false)?;
    transaction.switch_shortcut(plan, false)?;
    transaction.verify_cohort(plan, false)?;
    let ready = transaction.ready(plan, false)?;
    ready.check(plan, false)?;
    let finished = journal.next(Phase::RolledBack, Some(ready));
    transaction.write_journal(Host::Wsl, &finished)?;
    transaction.write_journal(Host::Windows, &finished)?;
    Ok(Outcome::RolledBack)
}

#[cfg(test)]
mod tests;
