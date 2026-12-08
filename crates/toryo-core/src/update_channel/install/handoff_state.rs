//! Execute a handoff's pointer changes using the existing schema 1 state file.

use super::*;
use crate::update_channel::handoff::{
    store::{check_directory, check_file, check_installation_root},
    AcceptedRelease, Cohort, Host, Journal, JournalStore, Operation, Phase, Plan, Slots,
};

/// Signed update metadata and immutable slots prepared without switching the installation.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StagedApply {
    pub channel: String,
    pub sequence: u64,
    pub signed_channel: String,
    pub slots: Slots,
}

/// An exclusively leased installation on the host running this code. The
/// caller authenticates the install identity before using the handoff journal.
pub struct HandoffInstallation {
    root: PathBuf,
    _lease: InstallationLease,
}

impl HandoffInstallation {
    pub fn lock(root: &Path) -> Result<Self> {
        check_installation_root(root)?;
        check_installation_file(&root.join("installation.lock"))?;
        Self::try_lock_checked(root)?
            .context("installation is busy; close the managed processes before updating")
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn try_lock(root: &Path) -> Result<Option<Self>> {
        check_installation_root(root)?;
        check_installation_file(&root.join("installation.lock"))?;
        Self::try_lock_checked(root)
    }

    fn try_lock_checked(root: &Path) -> Result<Option<Self>> {
        let Some(lease) = try_exclusive(root)? else {
            return Ok(None);
        };
        check_file(&state_path(root))?;
        Ok(Some(Self {
            root: root.to_owned(),
            _lease: lease,
        }))
    }

    pub fn journal_store(&self) -> Result<JournalStore> {
        JournalStore::open(&self.root)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::update_channel) fn enroll_linux(&self, id: &str, fingerprint: &str, expected_digest: &str) -> Result<()> {
        let state = Self::state_for_launch(&self.root)?;
        ensure!(
            state.channel_digest == expected_digest,
            "WSL has a different accepted signed release"
        );
        ensure!(handoff::valid_install_id(id), "invalid install identity");
        let public = self.root.join("trusted-public-key");
        check_file(&public)?;
        ensure!(hash(&read_bytes(&public)?) == fingerprint, "WSL trusts a different key");
        let identity = self.root.join("handoff-install-id");
        check_installation_file(&identity)?;
        if identity.exists() {
            ensure!(read_bytes(&identity)? == id.as_bytes(), "WSL is enrolled to a different installation");
        }
        self.retain_enrollment_manifests(&state)?;
        if !identity.exists() {
            atomic_write(&identity, id.as_bytes())?;
        }
        Ok(())
    }

    /// Restore missing legacy manifests and verify the slots for enrollment.
    #[cfg(any(windows, test))]
    pub(in crate::update_channel) fn migration_cohort(&self) -> Result<Cohort> {
        let state = Self::state_for_launch(&self.root)?;
        self.retain_enrollment_manifests(&state)?;
        Ok(planned_versions(&state.current))
    }

    fn retain_enrollment_manifests(&self, state: &State) -> Result<()> {
        let feed = crate::update_channel::installed_feed(&self.root, &state.channel);
        for versions in std::iter::once(&state.current).chain(state.previous.iter()) {
            for version in versions.values() {
                let directory = self.root.join("versions").join(&version.revision);
                check_directory(&directory)?;
                let manifest = directory.join(release::RETAINED_MANIFEST);
                check_installation_file(&manifest)?;
                if manifest.exists() {
                    continue;
                }
                // The legacy installer pinned this digest when it accepted the signed selection.
                // The feed head may have advanced since this cohort was installed.
                let source = Path::new("releases").join(&version.revision).join("manifest.json");
                let bytes = read_metadata(feed::open(&feed, &source)?)
                    .with_context(|| format!("read legacy release manifest for {}", version.revision))?;
                let release = verify_release_identity(&bytes, &version.revision, &version.digest)
                    .with_context(|| format!("verify legacy release manifest for {}", version.revision))?;
                ensure!(release.protocol == version.protocol, "installed protocol disagrees with manifest");
                atomic_write(&manifest, &bytes)?;
            }
            self.verify_artifacts(&planned_versions(versions))?;
        }
        Ok(())
    }

    /// Verify and stage exactly the requested signed sequence. The schema 1
    /// pointers and any completed journal stay intact until the updater runs.
    pub fn stage_apply(&self, feed: &Path, sequence: u64) -> Result<StagedApply> {
        let state = self.state_for_preparation()?;
        let key = self.root.join("trusted-public-key");
        check_file(&key)?;
        let name = &state.channel;
        let locator = release::channel_path(Path::new(""), name)?;
        let envelope = read_metadata(feed::open(feed, &locator)?)?;
        let channel = verify_channel(&envelope, name, &read_bytes(&key)?)?;
        check_channel_sequence(&state, &channel)?;
        check_known_revision(&state, &channel)?;
        ensure!(channel.sequence == sequence, "the signed channel no longer offers the selected sequence");
        if state.held.as_ref() == Some(&channel.revision) {
            ensure!(
                sequence > state.sequence
                    && state.channel_revision == channel.revision
                    && state.channel_digest == channel.manifest_sha256,
                "a held revision requires the same contents at a higher sequence"
            );
        }

        let manifest = release::ReleaseManifest::read(feed, &channel)?;
        let target = cohort((&manifest.release, &channel).into());
        ensure!(target != state.current, "the selected release is already installed");
        plan(&state.current, &target, ORDER)?;
        plan(&target, &state.current, ORDER.into_iter().rev())?;
        manifest.install(&self.root, feed, Platform::native()?)?;
        let slots = make_slots(&state, &target);
        self.verify_artifacts(&slots.target)?;
        Ok(StagedApply {
            channel: state.channel,
            sequence,
            signed_channel: String::from_utf8(envelope)?,
            slots,
        })
    }

    /// Remove obsolete versions after a matching handoff committed on both hosts.
    /// Held revisions and installations in recovery retain every version.
    pub fn prune_committed(&self, transaction_id: &str, host: Host) -> Result<bool> {
        let store = self.journal_store()?;
        let journal = store.read()?.context("missing completed handoff")?;
        ensure!(
            journal.plan.handoff.transaction_id == transaction_id && journal.phase == Phase::Committed,
            "installation has no matching committed handoff"
        );
        let state = load(&self.root)?;
        if state.held.is_some() || state.failure.is_some() || state.previous.is_none() {
            return Ok(false);
        }
        let slots = match host {
            Host::Windows => &journal.plan.windows,
            Host::Wsl => &journal.plan.wsl,
        };
        self.check_cohort(slots, true)?;
        ensure!(
            state.previous.as_ref() == Some(&versions(&slots.before))
                && state.sequence == journal.plan.sequence
                && state.channel == journal.plan.channel
                && state.channel_digest == journal.plan.manifest_sha256,
            "retained schema 1 state disagrees with the completed update"
        );
        self.verify_artifacts(&slots.before)?;
        check_directory(&self.root.join("versions"))?;
        fuzukue_server_protocol::update::prune_installed_versions(&self.root, |revision| {
            state.current.values()
                .chain(state.previous.iter().flat_map(|versions| versions.values()))
                .any(|version| version.revision == revision)
        })?;
        Ok(true)
    }

    /// Verify the retained previous cohort for a manual revert or recovery.
    pub fn stage_previous(&self) -> Result<Slots> {
        let state = self.state_for_preparation()?;
        let previous = state.previous.as_ref().context("installation has no previous slot")?;
        plan(&state.current, previous, ORDER.into_iter().rev())?;
        plan(previous, &state.current, ORDER)?;
        let slots = make_slots(&state, previous);
        self.verify_artifacts(&slots.target)?;
        Ok(slots)
    }

    #[cfg(target_os = "linux")]
    pub(in crate::update_channel) fn worker_revision(&self) -> Result<String> {
        Ok(self.state_for_preparation()?.current[&Role::Toryo].revision.clone())
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn current_cohort(&self) -> Result<Cohort> {
        Ok(planned_versions(&self.state_for_preparation()?.current))
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn client_launch_cohort(root: &Path) -> Result<Cohort> {
        check_file(&state_path(root))?;
        let state = Self::state_for_launch(root)?;
        let cohort = planned_versions(&state.current);
        Self::verify_artifacts_at(root, &cohort)?;
        Ok(cohort)
    }

    fn state_for_preparation(&self) -> Result<State> {
        let state = Self::state_for_launch(&self.root)?;
        self.verify_artifacts(&planned_versions(&state.current))?;
        Ok(state)
    }

    fn state_for_launch(root: &Path) -> Result<State> {
        if let Some(journal) = JournalStore::open(root)?.read()? {
            ensure!(
                journal.phase.is_terminal(),
                "an incomplete handoff must be recovered before staging another update"
            );
        }
        let state = load(root)?;
        ensure!(state.transaction.is_none(), "schema 1 update is incomplete");
        Ok(state)
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn previous_updater(
        &self,
        feed: Option<&Path>,
    ) -> Result<Vec<u8>> {
        updater_slot::previous_updater_locked(&self.root, feed)
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn check_updater(
        &self,
        version: &crate::update_channel::handoff::Version,
        digest: &str,
    ) -> Result<()> {
        ensure!(
            hash(&self.updater_payload(version)?) == digest,
            "signed updater payload disagrees with the handoff"
        );
        Ok(())
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn updater_payload(
        &self,
        version: &handoff::Version,
    ) -> Result<Vec<u8>> {
        use fuzukue_server_protocol::updater::{verified_payload, CARRIER};

        let release = self.retained_release(version)?;
        let artifact = release
            .windows_enrollment
            .iter()
            .find(|file| file.platform == WINDOWS_X64 && file.file == CARRIER)
            .context("handoff slot has no updater carrier")?;
        let directory = self
            .root
            .join("versions")
            .join(&version.revision)
            .join("server");
        check_directory(&directory)?;
        let path = directory.join(CARRIER);
        check_file(&path)?;
        verified_payload(&mut File::open(path)?, artifact)
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn wsl_participant_digest(
        &self,
        version: &crate::update_channel::handoff::Version,
    ) -> Result<String> {
        self.wsl_toryo_digest(version, "toryo")
    }

    #[cfg(windows)]
    pub(in crate::update_channel) fn wsl_toryo_digest(
        &self,
        version: &handoff::Version,
        name: &str,
    ) -> Result<String> {
        let release = self.retained_release(version)?;
        Ok(release
            .artifacts
            .iter()
            .find(|file| {
                file.platform == LINUX_X64 && file.role == Role::Toryo && file.file == name
            })
            .context("signed release has no WSL participant executable")?
            .sha256
            .clone())
    }

    #[cfg(windows)]
    fn retained_release(
        &self,
        version: &crate::update_channel::handoff::Version,
    ) -> Result<Release> {
        Self::retained_release_at(&self.root, version)
    }

    fn retained_release_at(root: &Path, version: &handoff::Version) -> Result<Release> {
        let directory = root.join("versions").join(&version.revision);
        check_directory(&directory)?;
        let manifest = directory.join(release::RETAINED_MANIFEST);
        check_file(&manifest)?;
        let release =
            verify_release_identity(&read_bytes(&manifest)?, &version.revision, &version.digest)?;
        ensure!(
            release.protocol == version.protocol,
            "installed protocol disagrees with handoff"
        );
        Ok(release)
    }

    /// Verify the stage 2 plan against the pinned signed channel and installed
    /// manifests. Match every schema 1 state, including mixed role pointers,
    /// against a state reachable through this specific plan.
    pub fn check(
        &self,
        journal: &Journal,
        host: Host,
        signed_channel: Option<&[u8]>,
    ) -> Result<()> {
        let (slots, transition) = self.transition(&journal.plan, host, signed_channel)?;
        self.verify_artifacts(&slots.before)?;
        self.verify_artifacts(&slots.target)?;
        let mut state = load(&self.root)?;
        state.failure = None;
        match journal.phase {
            Phase::Prepared | Phase::AbortIntent | Phase::Aborted => ensure!(
                state == transition.before,
                "prepared journal disagrees with the installed before state"
            ),
            Phase::CommitIntent | Phase::Committed => ensure!(
                transition.forward.last() == Some(&state),
                "commit journal disagrees with the installed target state"
            ),
            Phase::RolledBack => ensure!(
                transition
                    .rollback
                    .iter()
                    .any(|states| states.last() == Some(&state)),
                "rollback journal disagrees with the restored state"
            ),
            Phase::Switching | Phase::RollbackIntent => {
                transition.remaining(&state, false)?;
            }
        }
        Ok(())
    }

    /// Reconcile a forward or rollback switch. Each metadata replacement is
    /// safe to repeat after losing the peer response or stopping the updater.
    pub fn switch(
        &self,
        journal: &Journal,
        host: Host,
        signed_channel: Option<&[u8]>,
        target: bool,
    ) -> Result<()> {
        let phase = if target {
            Phase::Switching
        } else {
            Phase::RollbackIntent
        };
        ensure!(
            journal.phase == phase && self.journal_store()?.read()?.as_ref() == Some(journal),
            "installation has no matching durable switch intent"
        );
        let (slots, transition) = self.transition(&journal.plan, host, signed_channel)?;
        self.verify_artifacts(&slots.before)?;
        self.verify_artifacts(&slots.target)?;
        let state = load(&self.root)?;
        for state in transition.remaining(&state, target)? {
            write_json(&state_path(&self.root), &state)?;
        }
        Ok(())
    }

    /// Verify that the selected cohort is complete and has no mixed pointers
    /// left in the schema 1 transaction.
    pub fn check_cohort(&self, slots: &Slots, target: bool) -> Result<()> {
        let current = load(&self.root)?;
        let selected = if target { &slots.target } else { &slots.before };
        ensure!(
            current.transaction.is_none() && current.current == versions(selected),
            "installation did not reach the selected complete cohort"
        );
        self.verify_artifacts(selected)
    }

    fn transition<'a>(
        &self,
        handoff: &'a Plan,
        host: Host,
        signed_channel: Option<&[u8]>,
    ) -> Result<(&'a Slots, Transition)> {
        handoff.validate()?;
        let slots = match (Platform::native()?, host) {
            (WINDOWS_X64, Host::Windows) => &handoff.windows,
            (LINUX_X64, Host::Wsl) => &handoff.wsl,
            _ => bail!("handoff participant is running on the wrong platform"),
        };
        let target = &slots.target[&Role::Server];
        if handoff.operation == Operation::Apply {
            let public_path = self.root.join("trusted-public-key");
            check_file(&public_path)?;
            let public = read_bytes(&public_path)?;
            let channel = verify_channel(
                signed_channel.context("missing signed target channel")?,
                &handoff.channel,
                &public,
            )?;
            ensure!(
                channel.sequence == handoff.sequence
                    && channel.revision == target.revision
                    && channel.manifest_sha256 == target.digest,
                "signed channel does not select the handoff target"
            );
        }
        Ok((slots, Transition::new(handoff, slots)?))
    }

    fn verify_artifacts(&self, cohort: &Cohort) -> Result<()> {
        Self::verify_artifacts_at(&self.root, cohort)
    }

    fn verify_artifacts_at(root: &Path, cohort: &Cohort) -> Result<()> {
        let platform = Platform::native()?;
        for (&role, version) in cohort {
            let release_dir = root.join("versions").join(&version.revision);
            let role_dir = release_dir.join(role.name());
            check_directory(&role_dir)?;
            let release = Self::retained_release_at(root, version)?;
            for artifact in release
                .files()
                .filter(|artifact| artifact.platform == platform && artifact.role == role)
            {
                let path = role_dir.join(&artifact.file);
                check_file(&path)?;
                release::verify_copy(&path, None, artifact)?;
            }
        }
        Ok(())
    }
}

fn check_installation_file(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => check_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

struct Transition {
    before: State,
    forward: Vec<State>,
    rollback: Vec<Vec<State>>,
}

impl Transition {
    fn new(handoff: &Plan, slots: &Slots) -> Result<Self> {
        let AcceptedRelease {
            sequence,
            revision,
            digest,
            held,
        } = &slots.accepted;
        let before = State {
            schema: SCHEMA,
            channel: handoff.channel.clone(),
            sequence: *sequence,
            channel_revision: revision.clone(),
            channel_digest: digest.clone(),
            current: versions(&slots.before),
            previous: slots.previous.as_ref().map(versions),
            transaction: None,
            held: held.clone(),
            failure: None,
        };
        let mut target = before.clone();
        target.current = versions(&slots.target);
        let target_revision = target.current[&Role::Server].revision.clone();
        let kind = if handoff.operation == Operation::Apply {
            target.sequence = handoff.sequence;
            target.channel_revision.clone_from(&target_revision);
            target.channel_digest.clone_from(&handoff.manifest_sha256);
            target.previous = Some(before.current.clone());
            if target.held.as_ref() == Some(&target_revision) {
                target.held = None;
            }
            Change::Apply
        } else {
            target.held = Some(before.channel_revision.clone());
            target.previous = None;
            Change::Revert
        };
        let forward = steps(&before, &target, kind)?;
        let rollback = forward
            .iter()
            .map(|interrupted| {
                let mut restored = before.clone();
                if handoff.operation == Operation::Apply && *interrupted != before {
                    restored.sequence = interrupted.sequence;
                    restored
                        .channel_revision
                        .clone_from(&interrupted.channel_revision);
                    restored
                        .channel_digest
                        .clone_from(&interrupted.channel_digest);
                    restored.held = Some(target_revision.clone());
                }
                steps(interrupted, &restored, Change::Revert)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            before,
            forward,
            rollback,
        })
    }

    fn remaining(&self, current: &State, toward_target: bool) -> Result<Vec<State>> {
        let mut current = current.clone();
        // An old diagnostic doesn't change which role pointers were durable.
        current.failure = None;
        if toward_target {
            return after(&self.forward, &current)
                .context("schema 1 state is not a reachable forward handoff state");
        }
        for states in &self.rollback {
            if let Some(remaining) = after(states, &current) {
                return Ok(remaining);
            }
        }
        bail!("schema 1 state is not reachable while recovering this handoff")
    }
}

fn steps(before: &State, target: &State, kind: Change) -> Result<Vec<State>> {
    let mut order = ORDER;
    if kind == Change::Revert {
        order.reverse();
    }
    let order = plan(&before.current, &target.current, order)?;
    let mut states = vec![before.clone()];
    if !order.is_empty() {
        let mut mixed = target.clone();
        mixed.current.clone_from(&before.current);
        mixed.previous.clone_from(&before.previous);
        mixed.transaction = Some(Transaction {
            kind,
            order: order.clone(),
            next: 0,
            before: before.current.clone(),
            target: target.current.clone(),
        });
        states.push(mixed.clone());
        for (index, role) in order.into_iter().enumerate() {
            mixed.current.insert(role, target.current[&role].clone());
            mixed
                .transaction
                .as_mut()
                .expect("transaction was initialized")
                .next = index + 1;
            states.push(mixed.clone());
        }
    }
    if before != target {
        states.push(target.clone());
    }
    Ok(states)
}

fn after(states: &[State], current: &State) -> Option<Vec<State>> {
    let position = states.iter().position(|state| state == current)?;
    Some(states[position + 1..].to_vec())
}

fn make_slots(state: &State, target: &Versions) -> Slots {
    Slots {
        before: planned_versions(&state.current),
        target: planned_versions(target),
        previous: state.previous.as_ref().map(planned_versions),
        accepted: AcceptedRelease {
            sequence: state.sequence,
            revision: state.channel_revision.clone(),
            digest: state.channel_digest.clone(),
            held: state.held.clone(),
        },
    }
}

fn planned_versions(versions: &Versions) -> Cohort {
    versions.iter().map(|(&role, version)| (role, handoff::Version {
        revision: version.revision.clone(),
        digest: version.digest.clone(),
        protocol: version.protocol,
    })).collect()
}

fn versions(cohort: &Cohort) -> Versions {
    cohort
        .iter()
        .map(|(&role, version)| {
            (
                role,
                Version {
                    revision: version.revision.clone(),
                    digest: version.digest.clone(),
                    protocol: version.protocol,
                },
            )
        })
        .collect()
}
