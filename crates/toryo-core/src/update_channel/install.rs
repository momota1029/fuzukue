use super::*;

mod handoff_state;
mod updater_slot;
pub use handoff_state::{HandoffInstallation, StagedApply};
pub use updater_slot::previous_updater;

use fuzukue_server_protocol::update::{Component, Phase, Status};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions, TryLockError},
    path::PathBuf,
    process::Command,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Version {
    revision: String,
    digest: String,
    protocol: Protocol,
}

impl From<(&Release, &Channel)> for Version {
    fn from((release, channel): (&Release, &Channel)) -> Self {
        Self {
            revision: release.revision.clone(),
            protocol: release.protocol,
            digest: channel.manifest_sha256.clone(),
        }
    }
}

type Versions = BTreeMap<Role, Version>;

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct State {
    schema: u32,
    channel: String,
    sequence: u64,
    channel_revision: String,
    channel_digest: String,
    current: Versions,
    previous: Option<Versions>,
    transaction: Option<Transaction>,
    held: Option<String>,
    failure: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Transaction {
    kind: Change,
    order: Vec<Role>,
    next: usize,
    before: Versions,
    target: Versions,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Apply,
    Revert,
}

fn forbid_legacy_handoff(root: &Path) -> Result<()> {
    #[cfg(windows)]
    match fs::symlink_metadata(root.join(handoff::NATIVE_OPT_IN)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspect native orchestration opt-in"),
        Ok(_) => bail!("this installation opted in to native orchestration"),
    }
    let path = root.join(handoff::store::JOURNAL_NAME);
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).context("inspect handoff journal before using the legacy launcher")
        }
        Ok(_) => bail!(
            "this installation requires v1 handoff reconciliation before using the legacy launcher"
        ),
    }
}

fn state_path(root: &Path) -> PathBuf {
    root.join("state.json")
}

fn load(root: &Path) -> Result<State> {
    let state: State = read_json(&state_path(root))?;
    if state.schema != SCHEMA {
        bail!("unsupported installation schema");
    }
    validate_versions(&state.current)?;
    if let Some(previous) = &state.previous {
        validate_versions(previous)?;
    }
    if let Some(transaction) = &state.transaction {
        validate_versions(&transaction.before)?;
        validate_versions(&transaction.target)?;
        if transaction.next > transaction.order.len() {
            bail!("invalid update journal position");
        }
    }
    Ok(state)
}

fn validate_versions(versions: &Versions) -> Result<()> {
    for role in ORDER {
        let version = versions
            .get(&role)
            .context("installation is missing a component")?;
        revision(&version.revision)?;
        if !version.protocol.valid() {
            bail!("invalid installed protocol window");
        }
    }
    Ok(())
}

pub(super) struct InstallationLease(File);

impl Drop for InstallationLease {
    fn drop(&mut self) {
        // On Unix a child can retain the open file description until exec.
        // Unlock explicitly so ending the lease does not depend on that child.
        let _ = self.0.unlock();
    }
}

fn lock_file(root: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("installation.lock"))?)
}

fn shared(root: &Path) -> Result<InstallationLease> {
    let file = lock_file(root)?;
    file.lock_shared()?;
    Ok(InstallationLease(file))
}

fn try_exclusive(root: &Path) -> Result<Option<InstallationLease>> {
    let file = lock_file(root)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(InstallationLease(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn exclusive(root: &Path) -> Result<InstallationLease> {
    try_exclusive(root)?
        .context("installation is busy; close the managed processes before updating")
}

fn installed(root: &Path, role: Role, version: &Version) -> PathBuf {
    root.join("versions")
        .join(&version.revision)
        .join(role.name())
}

fn check_installed(root: &Path, versions: &Versions) -> Result<()> {
    let platform = Platform::native()?;
    for (&role, version) in versions {
        let directory = installed(root, role, version);
        for file in platform.files(role) {
            if !directory
                .join(file)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
            {
                bail!(
                    "installed files for {} {} are incomplete",
                    role.name(),
                    version.revision
                );
            }
        }
    }
    Ok(())
}

fn cohort(version: Version) -> Versions {
    ORDER
        .into_iter()
        .map(|role| (role, version.clone()))
        .collect()
}

pub(super) fn init(root: &Path, feed: &Path, public: &Path, name: &str) -> Result<()> {
    fs::create_dir_all(root)?;
    let _lock = exclusive(root)?;
    if state_path(root).exists() {
        bail!("installation is already initialized");
    }
    let key = read_bytes(public)?;
    let channel = release::read_channel(feed, name, &key)?;
    let manifest = release::ReleaseManifest::read(feed, &channel)?;
    manifest.install(root, feed, Platform::native()?)?;
    atomic_write(&root.join("trusted-public-key"), &key)?;
    if let Some(locator) = feed::locator(feed)?.to_str() {
        atomic_write(
            &root.join(fuzukue_server_protocol::update::FEED_SOURCE_FILE),
            locator.as_bytes(),
        )?;
    }
    write_json(
        &state_path(root),
        &State {
            schema: SCHEMA,
            channel: name.into(),
            sequence: channel.sequence,
            channel_revision: channel.revision.clone(),
            channel_digest: channel.manifest_sha256.clone(),
            current: cohort((&manifest.release, &channel).into()),
            previous: None,
            transaction: None,
            held: None,
            failure: None,
        },
    )
}

fn compatible(versions: &Versions) -> bool {
    ORDER.windows(2).all(|pair| {
        versions[&pair[0]]
            .protocol
            .compatible(versions[&pair[1]].protocol)
    })
}

fn plan(
    current: &Versions,
    target: &Versions,
    order: impl IntoIterator<Item = Role>,
) -> Result<Vec<Role>> {
    let mut mix = current.clone();
    let mut steps = Vec::new();
    for role in order {
        if mix[&role] == target[&role] {
            continue;
        }
        mix.insert(role, target[&role].clone());
        if !compatible(&mix) {
            bail!(
                "{} would exceed the negotiated neighbour window; use a compatible intermediate release",
                role.name()
            );
        }
        steps.push(role);
    }
    Ok(steps)
}

fn check_peers(versions: &Versions, peers: &[(Role, Protocol)]) -> Result<()> {
    if let Some((role, _)) = peers
        .iter()
        .find(|(role, protocol)| !versions[role].protocol.compatible(*protocol))
    {
        bail!(
            "{} would be incompatible with its other-OS neighbour",
            role.name()
        );
    }
    Ok(())
}

pub(super) fn protocol(root: &Path, role: Role) -> Result<Protocol> {
    Ok(load(root)?.current[&role].protocol)
}

/// Check the configured signed channel while managed processes still hold their lease.
pub(super) fn check(root: &Path, feed: &Path, name: &str) -> Result<bool> {
    Ok(available_sequence(root, feed, name)?.is_some())
}

pub(super) fn available_sequence(root: &Path, feed: &Path, name: &str) -> Result<Option<u64>> {
    forbid_legacy_handoff(root)?;
    let state = load(root)?;
    ensure!(
        state.channel == name,
        "installation is pinned to the {} channel",
        state.channel
    );
    if let Some(transaction) = &state.transaction {
        return Ok(matches!(transaction.kind, Change::Apply).then_some(state.sequence));
    }
    let channel = checked_channel(root, feed, name, &state)?;
    if state.held.as_ref() == Some(&channel.revision) {
        return Ok(None);
    }
    if channel.sequence == state.sequence
        && ORDER
            .iter()
            .all(|role| state.current[role].revision == channel.revision)
    {
        return Ok(None);
    }
    let (release, _) = release::read_release(feed, &channel)?;
    check_known_revision(&state, &channel)?;
    let version = Version::from((&release, &channel));
    let target = ORDER
        .into_iter()
        .map(|role| (role, version.clone()))
        .collect();
    plan(&state.current, &target, ORDER)?;
    Ok(Some(channel.sequence))
}

fn checked_channel(root: &Path, feed: &Path, name: &str, state: &State) -> Result<Channel> {
    let key = read_bytes(&root.join("trusted-public-key"))?;
    let channel = release::read_channel(feed, name, &key)?;
    check_channel_sequence(state, &channel)?;
    Ok(channel)
}

fn check_channel_sequence(state: &State, channel: &Channel) -> Result<()> {
    ensure!(
        channel.sequence >= state.sequence,
        "channel sequence went backwards"
    );
    if channel.sequence == state.sequence {
        ensure!(
            state.channel_revision == channel.revision
                && state.channel_digest == channel.manifest_sha256,
            "channel changed without advancing its sequence"
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) use supervisor::supervise;

pub(super) fn apply(
    root: &Path,
    feed: &Path,
    name: &str,
    peer: Option<(Role, Protocol)>,
) -> Result<()> {
    apply_roles(root, feed, name, peer.as_slice(), &ORDER)
}

pub(super) fn apply_apps(root: &Path, feed: &Path, name: &str, toryos: &[Protocol]) -> Result<()> {
    let peers: Vec<_> = toryos.iter().map(|&peer| (Role::Server, peer)).collect();
    apply_roles(root, feed, name, &peers, &ORDER[1..])
}

pub(super) fn apply_client(root: &Path, feed: &Path, name: &str, server: Protocol) -> Result<()> {
    apply_roles(root, feed, name, &[(Role::Client, server)], &[Role::Client])
}

fn apply_roles(
    root: &Path,
    feed: &Path,
    name: &str,
    peers: &[(Role, Protocol)],
    roles: &[Role],
) -> Result<()> {
    let _lock = exclusive(root)?;
    forbid_legacy_handoff(root)?;
    let mut state = load(root)?;
    let expected = std::env::var("FUZUKUE_UPDATE_EXPECT_SEQUENCE")
        .ok()
        .map(|value| value.parse())
        .transpose()?;
    let result = apply_locked(root, feed, name, peers, roles, &mut state, expected);
    record_failure(root, result)
}

fn apply_locked(
    root: &Path,
    feed: &Path,
    name: &str,
    peers: &[(Role, Protocol)],
    roles: &[Role],
    state: &mut State,
    expected: Option<u64>,
) -> Result<()> {
    if state.channel != name {
        bail!("installation is pinned to the {} channel", state.channel);
    }
    if let Some(transaction) = &state.transaction {
        ensure!(
            expected.is_none_or(|sequence| state.sequence == sequence),
            "the interrupted transaction has a different sequence"
        );
        match transaction.kind {
            Change::Apply => {
                ensure!(
                    transaction.order.iter().all(|role| roles.contains(role)),
                    "resume the pending whole-installation update while its Toryo is stopped"
                );
                check_peers(&transaction.target, peers)?;
                return finish(root, state);
            }
            Change::Revert => bail!("resume the pending manual revert first"),
        }
    }
    let channel = checked_channel(root, feed, name, state)?;
    ensure!(
        expected.is_none_or(|sequence| channel.sequence == sequence),
        "the signed channel no longer offers the selected sequence"
    );
    let held = state.held.as_ref() == Some(&channel.revision);
    if held {
        if expected.is_some() {
            // The restart request selects a signed sequence. Retrying a held release
            // requires a fresh publication of the same release.
            ensure!(
                channel.sequence > state.sequence,
                "the held revision requires a higher channel sequence"
            );
            ensure!(
                state.channel_revision != channel.revision
                    || state.channel_digest == channel.manifest_sha256,
                "a known revision has changed contents"
            );
        } else if channel.sequence > state.sequence {
            bail!("this revision is held after manual rollback");
        }
    }
    if channel.sequence == state.sequence
        && (held
            || roles
                .iter()
                .all(|role| state.current[role].revision == channel.revision))
    {
        check_peers(&state.current, peers)?;
        state.failure = None;
        write_json(&state_path(root), &state)?;
        if !held {
            prune_versions(root, state);
        }
        return Ok(());
    }
    let manifest = release::ReleaseManifest::read(feed, &channel)?;
    check_known_revision(state, &channel)?;
    let version: Version = (&manifest.release, &channel).into();
    let mut target = state.current.clone();
    for &role in roles {
        target.insert(role, version.clone());
    }
    check_peers(&target, peers)?;
    let order = plan(&state.current, &target, roles.iter().copied())?;
    if order.is_empty() {
        advance(state, channel);
        return write_json(&state_path(root), &state);
    }
    manifest.install(root, feed, Platform::native()?)?;
    state.transaction = Some(Transaction {
        kind: Change::Apply,
        order,
        next: 0,
        before: state.current.clone(),
        target,
    });
    advance(state, channel);
    write_json(&state_path(root), &state)?;
    finish(root, state)
}

fn check_known_revision(state: &State, channel: &Channel) -> Result<()> {
    for version in state
        .current
        .values()
        .chain(state.previous.iter().flat_map(|v| v.values()))
    {
        if version.revision == channel.revision && version.digest != channel.manifest_sha256 {
            bail!("a known revision has changed contents");
        }
    }
    Ok(())
}

fn advance(state: &mut State, channel: Channel) {
    if state.held.as_ref() == Some(&channel.revision) {
        state.held = None;
    }
    state.sequence = channel.sequence;
    state.channel_revision = channel.revision;
    state.channel_digest = channel.manifest_sha256;
    state.failure = None;
}

pub(super) fn revert(root: &Path, peer: Option<(Role, Protocol)>) -> Result<()> {
    revert_roles(root, peer.as_slice(), &ORDER)
}

pub(super) fn revert_apps(root: &Path, toryos: &[Protocol]) -> Result<()> {
    let peers: Vec<_> = toryos.iter().map(|&peer| (Role::Server, peer)).collect();
    revert_roles(root, &peers, &ORDER[1..])
}

pub(super) fn revert_client(root: &Path, server: Protocol) -> Result<()> {
    revert_roles(root, &[(Role::Client, server)], &[Role::Client])
}

fn revert_roles(root: &Path, peers: &[(Role, Protocol)], roles: &[Role]) -> Result<()> {
    let _lock = exclusive(root)?;
    forbid_legacy_handoff(root)?;
    let mut state = load(root)?;
    let result = revert_locked(root, peers, roles, &mut state);
    record_failure(root, result)
}

fn revert_locked(
    root: &Path,
    peers: &[(Role, Protocol)],
    roles: &[Role],
    state: &mut State,
) -> Result<()> {
    if let Some(transaction) = state
        .transaction
        .as_ref()
        .filter(|t| matches!(t.kind, Change::Revert))
    {
        ensure!(
            transaction.order.iter().all(|role| roles.contains(role)),
            "resume the pending whole-installation rollback while its Toryo is stopped"
        );
        check_peers(&transaction.target, peers)?;
        return finish(root, state);
    }
    if state.transaction.is_none()
        && state.previous.is_none()
        && state.held.as_ref() == Some(&state.channel_revision)
    {
        check_peers(&state.current, peers)?;
        state.failure = None;
        return write_json(&state_path(root), &state);
    }
    let before = if let Some(transaction) = &state.transaction {
        ensure!(
            transaction.order.iter().all(|role| roles.contains(role)),
            "revert the pending whole-installation update while its Toryo is stopped"
        );
        &transaction.before
    } else {
        state
            .previous
            .as_ref()
            .context("there is no previous update to revert")?
    };
    let mut target = state.current.clone();
    for &role in roles {
        target.insert(role, before[&role].clone());
    }
    let order = plan(&state.current, &target, roles.iter().rev().copied())?;
    check_peers(&target, peers)?;
    check_installed(root, &target)?;
    state.transaction = Some(Transaction {
        kind: Change::Revert,
        order,
        next: 0,
        before: state.current.clone(),
        target,
    });
    state.held = Some(state.channel_revision.clone());
    state.failure = None;
    write_json(&state_path(root), &state)?;
    finish(root, state)
}

fn record_failure(root: &Path, result: Result<()>) -> Result<()> {
    if let Err(ref error) = result {
        // Reload the last durable pointer instead of committing an in-memory step.
        if let Ok(mut committed) = load(root) {
            committed.failure = Some(format!("{error:#}"));
            write_json(&state_path(root), &committed)?;
        }
    }
    result
}

fn finish(root: &Path, state: &mut State) -> Result<()> {
    let transaction = state
        .transaction
        .as_ref()
        .context("missing update journal")?;
    check_installed(root, &transaction.target)?;
    while let Some(role) = state
        .transaction
        .as_ref()
        .and_then(|t| t.order.get(t.next))
        .copied()
    {
        let transaction = state.transaction.as_mut().expect("journal exists");
        state
            .current
            .insert(role, transaction.target[&role].clone());
        transaction.next += 1;
        write_json(&state_path(root), &state)?;
        eprintln!(
            "update: {} -> {}",
            role.name(),
            state.current[&role].revision
        );
    }
    let transaction = state.transaction.take().expect("journal exists");
    state.previous = match transaction.kind {
        Change::Apply => Some(transaction.before),
        Change::Revert => None,
    };
    state.failure = None;
    write_json(&state_path(root), &state)?;
    if matches!(transaction.kind, Change::Apply) {
        prune_versions(root, state);
    }
    Ok(())
}

fn prune_versions(root: &Path, state: &State) {
    if let Err(error) =
        fuzukue_server_protocol::update::prune_installed_versions(root, |revision| {
            state
                .current
                .values()
                .chain(state.previous.iter().flat_map(|versions| versions.values()))
                .any(|version| version.revision == revision)
        })
    {
        eprintln!("Could not remove obsolete installed versions: {error}");
    }
}

pub(super) fn run(root: &Path, args: &[std::ffi::OsString]) -> Result<()> {
    let (root, _lease, state) = launch_state(root)?;
    run_child(Command::new(&args[0]), &args[1..], &root, &state)
}

#[cfg(windows)]
pub(super) fn start_windows(
    root: &Path,
    fallback: &Path,
    args: &[std::ffi::OsString],
) -> Result<()> {
    use std::os::windows::process::CommandExt;

    use fuzukue_server_protocol::resident;
    let profile = root.parent().context("missing Windows profile directory")?;
    let background = args.iter().any(|arg| arg == "-Background");
    let interactive = !background && !args.iter().any(|arg| arg == "-NoClient");
    let attach_only = std::env::var_os("FUZUKUE_RESIDENT_ATTACH_ONLY").is_some();
    if attach_only && interactive && resident::enabled(profile)? {
        // The script's session owner may still be starting the Rust launcher.
        resident::request_client(profile)?;
        return Ok(());
    }
    if attach_only || background && !resident::enabled(profile)? {
        return Ok(());
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("windows-launcher.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            if interactive && resident::enabled(profile)? {
                resident::request_client(profile)?;
            }
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    }
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").context("missing SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let updater = std::env::current_exe()?;
    let mut startup = std::env::var_os("FUZUKUE_UPDATE_ON_START").is_some();
    loop {
        forbid_legacy_handoff(root)?;
        let state = load(root)?;
        let installed =
            installed(root, Role::Server, &state.current[&Role::Server]).join(WINDOWS_LAUNCHER);
        let script = if !startup && installed.is_file() {
            &installed
        } else {
            fallback
        };
        startup = false;
        let status = Command::new(&powershell)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script)
            .arg("-FollowUpdates")
            .env("FUZUKUE_WINDOWS_UPDATER", &updater)
            .env("FUZUKUE_RESIDENT_LAUNCHER", "1")
            .env("FUZUKUE_RESIDENT_BACKGROUND", if background { "1" } else { "0" })
            // An older signed supervisor may still be selected during rollback.
            .args(args.iter().filter(|arg| *arg != "-Background"))
            .status()?;
        match status.code() {
            Some(75) => continue, // The newly selected release may contain a newer supervisor.
            Some(0) => return Ok(()),
            _ => bail!("Windows supervisor exited with {status}"),
        }
    }
}

pub(super) fn launch_client(root: &Path, args: &[std::ffi::OsString]) -> Result<()> {
    let (root, _lease, state) = launch_state(root)?;
    let client = installed(&root, Role::Client, &state.current[&Role::Client])
        .join(&Platform::native()?.files(Role::Client)[0]);
    run_child(Command::new(client), args, &root, &state)
}

/// Check the configured signed feed after a normally closed client releases its lease.
pub(super) fn follow_client(
    root: &Path,
    feed: &Path,
    name: &str,
    server: Protocol,
    args: &[std::ffi::OsString],
) -> Result<()> {
    loop {
        let (root, lease, state) = launch_state(root)?;
        let current = &state.current[&Role::Client];
        check_peers(&state.current, &[(Role::Client, server)])?;
        let client = installed(&root, Role::Client, current)
            .join(&Platform::native()?.files(Role::Client)[0]);
        run_child(Command::new(client), args, &root, &state)?;
        drop(lease);

        apply_client(&root, feed, name, server)?;
        if load(&root)?.current[&Role::Client] == *current {
            return Ok(());
        }
    }
}

pub(super) fn server_path(root: &Path) -> Result<PathBuf> {
    let (root, _lease, state) = launch_state(root)?;
    Ok(
        installed(&root, Role::Server, &state.current[&Role::Server])
            .join(&Platform::native()?.files(Role::Server)[0]),
    )
}

fn launch_state(root: &Path) -> Result<(PathBuf, InstallationLease, State)> {
    let root = std::path::absolute(root)?;
    let lock = shared(&root)?;
    forbid_legacy_handoff(&root)?;
    let state = load(&root)?;
    if state.transaction.is_some() {
        bail!("finish or revert the interrupted update before starting this installation");
    }
    check_installed(&root, &state.current)?;
    Ok((root, lock, state))
}

fn run_child(
    mut command: Command,
    args: &[std::ffi::OsString],
    root: &Path,
    state: &State,
) -> Result<()> {
    #[cfg(windows)]
    if std::env::var_os("FUZUKUE_WINDOWS_UPDATER").is_some() {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command.args(args);
    managed_environment(&mut command, root, state);
    let status = command.status()?;
    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

fn managed_environment(command: &mut Command, root: &Path, state: &State) {
    command.env("FUZUKUE_UPDATE_INSTALL", root);
    for (role, variable) in [
        (Role::Toryo, "FUZUKUE_UPDATE_TORYO_DIR"),
        (Role::Server, "FUZUKUE_UPDATE_SERVER_DIR"),
        (Role::Client, "FUZUKUE_UPDATE_CLIENT_DIR"),
    ] {
        command.env(variable, installed(root, role, &state.current[&role]));
    }
}

#[cfg(target_os = "linux")]
mod supervisor;

pub(super) fn status(root: &Path) -> Result<Status> {
    let state = load(root)?;
    let (phase, detail) = if let Some(error) = state.failure {
        (Phase::Failed, Some(error))
    } else if let Some(transaction) = &state.transaction {
        (
            Phase::Switching,
            transaction
                .order
                .get(transaction.next)
                .map(|role| role.name().into()),
        )
    } else if state.held.as_ref() == Some(&state.channel_revision) {
        (Phase::Reverted, Some(state.channel_revision.clone()))
    } else if try_exclusive(root)?.is_none() {
        (
            Phase::Busy,
            Some("Managed processes hold the update lease".into()),
        )
    } else {
        (Phase::Ready, None)
    };
    Ok(Status {
        platform: Platform::native()?.name(),
        channel: state.channel,
        sequence: state.sequence,
        phase,
        detail,
        components: state
            .current
            .iter()
            .map(|(&role, current)| Component {
                name: role.name().into(),
                current: current.revision.clone(),
                previous: state
                    .previous
                    .as_ref()
                    .map(|versions| versions[&role].revision.clone()),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair as _},
    };

    const PRIOR: &str = "1111111111111111111111111111111111111111";
    const HELD: &str = "2222222222222222222222222222222222222222";
    const CHANNEL: &str = "dogfood";

    struct RollbackFixture {
        _sandbox: tempfile::TempDir,
        root: PathBuf,
        feed: PathBuf,
        key: Ed25519KeyPair,
    }

    impl RollbackFixture {
        fn new() -> Result<Self> {
            Self::with_server(None)
        }

        fn with_server(server: Option<&[u8]>) -> Result<Self> {
            let sandbox = tempfile::tempdir()?;
            let public = sandbox.path().join("public");
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            let fixture = Self {
                root: sandbox.path().join("installation"),
                feed: sandbox.path().join("feed"),
                _sandbox: sandbox,
                key: Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap(),
            };
            fs::write(&public, fixture.key.public_key().as_ref())?;
            fixture.write_release_with_server(PRIOR, server)?;
            fixture.write_release_with_server(HELD, server)?;
            fixture.offer(PRIOR, 3, true)?;
            init(&fixture.root, &fixture.feed, &public, CHANNEL)?;
            fixture.offer(HELD, 4, true)?;
            apply(&fixture.root, &fixture.feed, CHANNEL, None)?;
            revert(&fixture.root, None)?;
            fixture.assert_held()?;
            Ok(fixture)
        }

        fn write_release(&self, revision: &str) -> Result<()> {
            self.write_release_with_server(revision, None)
        }

        fn write_release_with_server(&self, revision: &str, server: Option<&[u8]>) -> Result<()> {
            let directory = self.feed.join("releases").join(revision);
            let mut platforms = vec![LINUX_X64, WINDOWS_X64, Platform::native()?];
            platforms.sort_unstable();
            platforms.dedup();
            let mut artifacts = Vec::new();
            for platform in platforms {
                for role in ORDER {
                    for file in platform.files(role) {
                        let fixture = format!("{revision}/{file}");
                        let bytes = match (platform, role, file.as_str(), server) {
                            (WINDOWS_X64, Role::Server, "fuzukue-server.exe", Some(server)) => server,
                            _ => fixture.as_bytes(),
                        };
                        let artifact = Artifact {
                            platform,
                            role,
                            file,
                            size: bytes.len() as u64,
                            sha256: hash(bytes),
                        };
                        let path = artifact.path(&directory);
                        fs::create_dir_all(path.parent().unwrap())?;
                        fs::write(path, bytes)?;
                        artifacts.push(artifact);
                    }
                }
            }
            write_json(
                &directory.join("manifest.json"),
                &Release {
                    schema: SCHEMA,
                    revision: revision.into(),
                    protocol: Protocol {
                        current: 3,
                        min: 1,
                        max: 3,
                    },
                    artifacts,
                    windows_launcher: None,
                    windows_enrollment: Vec::new(),
                },
            )
        }

        fn offer(&self, revision: &str, sequence: u64, valid_signature: bool) -> Result<()> {
            let release = self
                .feed
                .join("releases")
                .join(revision)
                .join("manifest.json");
            let payload = serde_json::to_vec(&Channel {
                schema: SCHEMA,
                name: CHANNEL.into(),
                sequence,
                revision: revision.into(),
                manifest_sha256: hash(&fs::read(release)?),
            })?;
            let signature = if valid_signature {
                STANDARD.encode(self.key.sign(&payload).as_ref())
            } else {
                STANDARD.encode([0; 64])
            };
            let head = release::channel_path(&self.feed, CHANNEL)?;
            fs::create_dir_all(head.parent().unwrap())?;
            write_json(
                &head,
                &SignedChannel {
                    payload: STANDARD.encode(payload),
                    signature,
                },
            )
        }

        fn apply_from_supervisor(&self, selected: u64) -> Result<()> {
            let _lease = exclusive(&self.root)?;
            let mut state = load(&self.root)?;
            apply_locked(
                &self.root,
                &self.feed,
                CHANNEL,
                &[],
                &ORDER,
                &mut state,
                Some(selected),
            )
        }

        fn assert_held(&self) -> Result<()> {
            let state = load(&self.root)?;
            assert_eq!(state.held.as_deref(), Some(HELD));
            assert_eq!(state.sequence, 4);
            assert!(state
                .current
                .values()
                .all(|version| version.revision == PRIOR));
            assert!(state.previous.is_none());
            assert!(state.transaction.is_none());
            Ok(())
        }
    }

    #[test]
    fn startup_sequence_requires_a_signed_offer_and_respects_rollback() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        let available = || available_sequence(&fixture.root, &fixture.feed, CHANNEL);
        assert_eq!(available()?, None);
        fixture.offer(PRIOR, 5, false)?;
        assert!(available().is_err());
        fixture.offer(PRIOR, 5, true)?;
        assert_eq!(available()?, Some(5));
        Ok(())
    }

    #[test]
    fn update_channel_reapplies_held_revision_only_at_the_selected_higher_sequence() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        assert!(fixture.apply_from_supervisor(4).is_err());
        fixture.assert_held()?;

        fixture.offer(HELD, 5, true)?;
        assert!(fixture.apply_from_supervisor(6).is_err());
        fixture.assert_held()?;
        fixture.apply_from_supervisor(5)?;

        let state = load(&fixture.root)?;
        assert_eq!(state.sequence, 5);
        assert!(state.held.is_none());
        assert!(state.transaction.is_none());
        assert!(state
            .current
            .values()
            .all(|version| version.revision == HELD));
        assert!(state
            .previous
            .unwrap()
            .values()
            .all(|version| version.revision == PRIOR));
        assert_eq!(status(&fixture.root)?.phase, Phase::Ready);
        Ok(())
    }

    #[test]
    fn update_channel_automatic_apply_keeps_the_rollback_hold() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        assert!(!check(&fixture.root, &fixture.feed, CHANNEL)?);
        apply(&fixture.root, &fixture.feed, CHANNEL, None)?;
        fixture.assert_held()?;

        fixture.offer(HELD, 5, true)?;
        assert!(!check(&fixture.root, &fixture.feed, CHANNEL)?);
        let error = apply(&fixture.root, &fixture.feed, CHANNEL, None).unwrap_err();
        assert!(error.to_string().contains("held after manual rollback"));
        fixture.assert_held()
    }

    #[test]
    fn update_channel_rejects_invalid_signature_when_reapplying_a_hold() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        fixture.offer(HELD, 5, false)?;
        let error = fixture.apply_from_supervisor(5).unwrap_err();
        assert!(error.to_string().contains("invalid channel signature"));
        fixture.assert_held()
    }

    #[test]
    fn update_channel_rejects_changed_contents_when_reapplying_a_hold() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        let manifest = fixture
            .feed
            .join("releases")
            .join(HELD)
            .join("manifest.json");
        let mut release: Release = read_json(&manifest)?;
        release.protocol.min = 2;
        write_json(&manifest, &release)?;
        fixture.offer(HELD, 5, true)?;

        let error = fixture.apply_from_supervisor(5).unwrap_err();
        assert!(error
            .to_string()
            .contains("a known revision has changed contents"));
        fixture.assert_held()
    }

    #[test]
    fn synthetic_sequence_six_state_round_trips_as_schema_one() -> Result<()> {
        let fixture = include_str!("fixtures/state-sequence-6.json");
        let root = tempfile::tempdir()?;
        fs::write(state_path(root.path()), fixture)?;
        let state = load(root.path())?;
        assert_eq!(state.sequence, 6);
        assert_eq!(state.channel_revision, HELD);
        assert!(state
            .current
            .values()
            .all(|version| version.revision == HELD));
        assert!(state
            .previous
            .as_ref()
            .unwrap()
            .values()
            .all(|version| version.revision == PRIOR));
        assert!(state.held.is_none());
        assert!(state.transaction.is_none());
        let original: serde_json::Value = serde_json::from_str(fixture)?;
        assert_eq!(serde_json::to_value(state)?, original);
        Ok(())
    }

    #[test]
    fn same_sequence_cannot_replace_the_signed_revision() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        fixture.offer(PRIOR, 4, true)?;
        assert!(check(&fixture.root, &fixture.feed, CHANNEL).is_err());
        assert!(apply(&fixture.root, &fixture.feed, CHANNEL, None).is_err());
        fixture.assert_held()
    }

    #[test]
    fn journal_interrupt_child() -> Result<()> {
        let Some(root) = std::env::var_os("FUZUKUE_TEST_JOURNAL_ROOT") else {
            return Ok(());
        };
        let root = Path::new(&root);
        let cut = std::env::var("FUZUKUE_TEST_JOURNAL_INDEX")?.parse()?;
        let after_commit = std::env::var("FUZUKUE_TEST_JOURNAL_AFTER")?.parse()?;
        state_write_interrupt::CUT.set(Some((cut, after_commit)));
        match std::env::var("FUZUKUE_TEST_JOURNAL_OPERATION")?.as_str() {
            "apply" => apply(root, &root.with_file_name("feed"), CHANNEL, None),
            "revert" => revert(root, None),
            _ => bail!("unknown journal test operation"),
        }
    }

    #[test]
    fn journal_resumes_after_process_exit_at_every_apply_and_revert_write() -> Result<()> {
        let writes = ORDER.len() + 2;
        let previous_toryo = std::env::var_os("FUZUKUE_STAGE1_PREVIOUS_TORYO")
            .filter(|_| std::env::var_os("FUZUKUE_STAGE1_WINDOWS_INTEROP").is_none());
        for operation in ["apply", "revert"] {
            for cut in 0..writes {
                for after_commit in [false, true] {
                    let fixture = RollbackFixture::new()?;
                    fixture.offer(HELD, 5, true)?;
                    let is_apply = operation == "apply";
                    if !is_apply {
                        fixture.apply_from_supervisor(5)?;
                    }
                    let initial = load(&fixture.root)?;
                    let output = Command::new(std::env::current_exe()?)
                        .args([
                            "--exact",
                            "update_channel::install::tests::journal_interrupt_child",
                        ])
                        .env("FUZUKUE_TEST_JOURNAL_ROOT", &fixture.root)
                        .env("FUZUKUE_TEST_JOURNAL_OPERATION", operation)
                        .env("FUZUKUE_TEST_JOURNAL_INDEX", cut.to_string())
                        .env("FUZUKUE_TEST_JOURNAL_AFTER", after_commit.to_string())
                        .env("FUZUKUE_UPDATE_EXPECT_SEQUENCE", "5")
                        .output()?;
                    assert_eq!(
                        output.status.code(),
                        Some(state_write_interrupt::EXIT_CODE),
                        "{operation} write {cut} after_commit={after_commit}: {} {}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );

                    let interrupted = load(&fixture.root)?;
                    if let Some(previous_toryo) = &previous_toryo {
                        let status = Command::new(previous_toryo)
                            .args(["update", "status"])
                            .arg(&fixture.root)
                            .output()?;
                        assert!(
                            status.status.success(),
                            "{operation} write {cut} after_commit={after_commit}: {status:?}"
                        );
                        let status: Status = serde_json::from_slice(&status.stdout)?;
                        assert_eq!(status.sequence, interrupted.sequence);
                    }
                    let committed = cut + usize::from(after_commit);
                    if committed == 0 {
                        assert_eq!(
                            serde_json::to_value(&interrupted)?,
                            serde_json::to_value(&initial)?
                        );
                    } else if committed < writes {
                        assert_eq!(interrupted.sequence, 5);
                        let journal = interrupted.transaction.as_ref().unwrap();
                        assert_eq!(journal.next, committed - 1);
                        for (index, role) in journal.order.iter().enumerate() {
                            let versions = if index < journal.next {
                                &journal.target
                            } else {
                                &journal.before
                            };
                            assert_eq!(interrupted.current[role], versions[role]);
                        }
                    } else {
                        assert!(interrupted.transaction.is_none());
                    }

                    if is_apply {
                        fixture.apply_from_supervisor(5)?;
                    } else {
                        revert(&fixture.root, None)?;
                    }
                    let recovered = load(&fixture.root)?;
                    assert_eq!(recovered.sequence, 5);
                    assert_eq!(recovered.channel_revision, HELD);
                    assert!(recovered.transaction.is_none());
                    assert!(recovered.failure.is_none());
                    assert_eq!(recovered.held.as_deref(), (!is_apply).then_some(HELD));
                    assert!(recovered
                        .current
                        .values()
                        .all(|v| v.revision == if is_apply { HELD } else { PRIOR }));
                    if is_apply {
                        assert!(recovered
                            .previous
                            .unwrap()
                            .values()
                            .all(|v| v.revision == PRIOR));
                    } else {
                        assert!(recovered.previous.is_none());
                    }
                    assert!(fixture.root.join("versions").join(PRIOR).is_dir());
                    assert!(fixture.root.join("versions").join(HELD).is_dir());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn enrollment_files_are_signed_selected_and_survive_apply_and_revert() -> Result<()> {
        const NEXT: &str = "3333333333333333333333333333333333333333";
        let fixture = RollbackFixture::new()?;
        fixture.write_release(NEXT)?;
        let directory = fixture.feed.join("releases").join(NEXT);
        let manifest = directory.join("manifest.json");
        let mut release: Release = read_json(&manifest)?;
        for (name, bytes) in [
            ("fuzukue-launcher.exe", b"synthetic launcher".as_slice()),
            ("fuzukue.ico", b"synthetic icon".as_slice()),
        ] {
            let artifact = Artifact {
                platform: WINDOWS_X64,
                role: Role::Server,
                file: name.into(),
                size: bytes.len() as u64,
                sha256: hash(bytes),
            };
            let path = artifact.path(&directory);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, bytes)?;
            release.windows_enrollment.push(artifact);
        }
        write_json(&manifest, &release)?;
        fixture.offer(NEXT, 5, true)?;
        let public = fs::read(fixture._sandbox.path().join("public"))?;
        let channel = release::read_channel(&fixture.feed, CHANNEL, &public)?;
        let (verified, source) = release::read_release(&fixture.feed, &channel)?;
        let windows = fixture._sandbox.path().join("windows");
        release::install_release(&windows, &verified, &fixture.feed, &source, WINDOWS_X64)?;
        assert_eq!(
            fs::read(
                windows
                    .join("versions")
                    .join(NEXT)
                    .join("server/fuzukue-launcher.exe")
            )?,
            b"synthetic launcher"
        );

        // A selected Windows artifact must be present and match its signed hash.
        let artifact_path = release.windows_enrollment[0].path(&directory);
        fs::write(&artifact_path, b"synthetic launcheR")?;
        let tampered = fixture._sandbox.path().join("tampered");
        assert!(release::install_release(
            &tampered,
            &verified,
            &fixture.feed,
            &source,
            WINDOWS_X64
        )
        .is_err());
        fs::remove_file(&artifact_path)?;
        let missing = fixture._sandbox.path().join("missing");
        assert!(
            release::install_release(&missing, &verified, &fixture.feed, &source, WINDOWS_X64)
                .is_err()
        );
        fs::write(&artifact_path, b"synthetic launcher")?;
        release.windows_enrollment[0].platform = LINUX_X64;
        assert!(validate(&release, &[LINUX_X64, WINDOWS_X64]).is_err());

        apply(&fixture.root, &fixture.feed, CHANNEL, None)?;
        assert!(load(&fixture.root)?
            .current
            .values()
            .all(|v| v.revision == NEXT));
        revert(&fixture.root, None)?;
        let state = load(&fixture.root)?;
        assert_eq!(state.sequence, 5);
        assert_eq!(state.held.as_deref(), Some(NEXT));
        assert!(state.current.values().all(|v| v.revision == PRIOR));
        assert!(fixture.root.join("versions").join(PRIOR).exists());
        assert!(fixture.root.join("versions").join(NEXT).exists());
        Ok(())
    }

    fn fixture_pe_header() -> Vec<u8> {
        let mut header = vec![0; 80];
        header[..2].copy_from_slice(b"MZ");
        header[60..64].copy_from_slice(&64_u32.to_le_bytes());
        header[64..70].copy_from_slice(b"PE\0\0\x64\x86");
        header
    }

    fn add_windows_updater(
        fixture: &RollbackFixture,
        revision: &str,
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        use fuzukue_server_protocol::updater::{CARRIER, OVERLAY_MAGIC};

        let source = fixture.feed.join("releases").join(revision);
        let manifest_path = source.join("manifest.json");
        let mut manifest: Release = read_json(&manifest_path)?;
        let mut carrier = fixture_pe_header();
        carrier.extend_from_slice(payload);
        carrier.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        carrier.extend_from_slice(OVERLAY_MAGIC);
        let artifact = Artifact {
            platform: WINDOWS_X64,
            role: Role::Server,
            file: CARRIER.into(),
            size: carrier.len() as u64,
            sha256: hash(&carrier),
        };
        fs::write(artifact.path(&source), &carrier)?;
        manifest.windows_enrollment.push(artifact);
        write_json(&manifest_path, &manifest)?;
        Ok(carrier)
    }

    #[test]
    fn handoff_checks_previous_updater_against_accepted_release() -> Result<()> {
        use fuzukue_server_protocol::updater::CARRIER;

        const PREVIOUS: &str = "3333333333333333333333333333333333333333";
        let fixture = RollbackFixture::new()?;
        fixture.write_release(PREVIOUS)?;
        let payload = fixture_pe_header();
        let mut carrier = add_windows_updater(&fixture, PREVIOUS, &payload)?;
        fixture.offer(PREVIOUS, 5, true)?;
        let public = fs::read(fixture._sandbox.path().join("public"))?;
        let channel = release::read_channel(&fixture.feed, CHANNEL, &public)?;
        let verified = release::ReleaseManifest::read(&fixture.feed, &channel)?;

        let root = fixture._sandbox.path().join("windows");
        verified.install(&root, &fixture.feed, WINDOWS_X64)?;
        #[cfg(unix)]
        fs::set_permissions(&root, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let mut schema1 = load(&fixture.root)?;
        schema1.previous = Some(cohort((&verified.release, &channel).into()));
        write_json(&state_path(&root), &schema1)?;
        assert_eq!(previous_updater(&root, None)?, payload);

        // Old installers retain the carrier and accepted digest, so they can
        // supply the same manifest from the historical release object.
        let previous = root.join("versions").join(PREVIOUS);
        let retained = previous.join(release::RETAINED_MANIFEST);
        fs::remove_file(&retained)?;
        fixture.offer(PRIOR, 6, true)?;
        assert!(previous_updater(&root, None).is_err());
        assert_eq!(previous_updater(&root, Some(&fixture.feed))?, payload);

        // A present but changed local manifest is an error, even with a feed.
        fs::write(&retained, b"{}")?;
        assert!(previous_updater(&root, Some(&fixture.feed)).is_err());
        fs::remove_file(retained)?;
        carrier[80] ^= 1;
        fs::write(previous.join("server").join(CARRIER), carrier)?;
        assert!(previous_updater(&root, Some(&fixture.feed)).is_err());
        Ok(())
    }

    #[test]
    fn handoff_stages_selected_release_without_moving_pointers() -> Result<()> {
        let fixture = RollbackFixture::new()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fixture.root, fs::Permissions::from_mode(0o700))?;
        }
        let original = fs::read(state_path(&fixture.root))?;
        let installation = HandoffInstallation::lock(&fixture.root)?;
        assert!(installation.stage_apply(&fixture.feed, 4).is_err());
        fixture.offer(HELD, 5, true)?;
        assert!(installation.stage_apply(&fixture.feed, 4).is_err());
        let staged = installation.stage_apply(&fixture.feed, 5)?;
        assert_eq!(staged.slots.before[&Role::Server].revision, PRIOR);
        assert_eq!(staged.slots.target[&Role::Server].revision, HELD);
        assert_eq!(staged.slots.accepted.sequence, 4);
        assert_eq!(fs::read(state_path(&fixture.root))?, original);
        assert!(installation.journal_store()?.read()?.is_none());
        Ok(())
    }

    #[cfg(any(target_os = "linux", windows))]
    mod handoff_state_tests {
        use super::*;
        use crate::update_channel::{
            handoff::{
                AcceptedRelease, Cohort, Host, Journal, Operation, Phase, Plan, Shortcut, Slots,
                WslIdentity,
            },
            state_write_interrupt::{CUT, EXIT_CODE},
        };
        use fuzukue_server_protocol::updater::Handoff;
        use std::process::Stdio;

        #[cfg(windows)]
        mod windows_tests {
            include!("install/handoff_windows_tests.rs");

            mod packaged {
                include!("install/handoff_packaged_tests.rs");
            }
        }

        #[test]
        fn native_enrollment_restores_manifestless_legacy_slots() -> Result<()> {
            const NEXT: &str = "3333333333333333333333333333333333333333";
            let fixture = RollbackFixture::new()?;
            let root = fixture._sandbox.path().join("legacy-installation");
            let public = fixture._sandbox.path().join("public");
            fixture.write_release(NEXT)?;
            fixture.offer(PRIOR, 6, true)?;
            init(&root, &fixture.feed, &public, CHANNEL)?;
            #[cfg(unix)]
            fs::set_permissions(
                &root,
                std::os::unix::fs::PermissionsExt::from_mode(0o700),
            )?;
            fixture.offer(HELD, 7, true)?;
            apply(&root, &fixture.feed, CHANNEL, None)?;
            fixture.offer(NEXT, 8, true)?;
            apply(&root, &fixture.feed, CHANNEL, None)?;
            for revision in [HELD, NEXT] {
                fs::remove_file(root.join("versions").join(revision).join(release::RETAINED_MANIFEST))?;
            }
            let original_state = fs::read(state_path(&root))?;
            let installation = HandoffInstallation::lock(&root)?;
            let previous_source = fixture.feed.join("releases").join(HELD).join("manifest.json");
            let previous_bytes = fs::read(&previous_source)?;
            let previous_destination = root.join("versions").join(HELD).join(release::RETAINED_MANIFEST);
            fs::write(&previous_source, b"{}")?;
            let error = installation.migration_cohort().unwrap_err();
            assert!(format!("{error:#}").contains("release manifest SHA-256 mismatch"));
            assert!(!previous_destination.exists());
            assert_eq!(fs::read(state_path(&root))?, original_state);

            fs::write(previous_source, &previous_bytes)?;
            assert_eq!(installation.migration_cohort()?[&Role::Server].revision, NEXT);
            assert_eq!(fs::read(previous_destination)?, previous_bytes);
            let current_source = fixture.feed.join("releases").join(NEXT).join("manifest.json");
            let current_destination = root.join("versions").join(NEXT).join(release::RETAINED_MANIFEST);
            assert_eq!(fs::read(current_destination)?, fs::read(current_source)?);
            fs::remove_dir_all(&fixture.feed)?;
            assert_eq!(installation.migration_cohort()?[&Role::Server].revision, NEXT);
            assert_eq!(fs::read(state_path(&root))?, original_state);
            Ok(())
        }

        fn host() -> Host {
            if cfg!(windows) {
                Host::Windows
            } else {
                Host::Wsl
            }
        }

        fn planned_cohort(versions: &Versions) -> Cohort {
            versions
                .iter()
                .map(|(&role, version)| {
                    (
                        role,
                        crate::update_channel::handoff::Version {
                            revision: version.revision.clone(),
                            digest: version.digest.clone(),
                            protocol: version.protocol,
                        },
                    )
                })
                .collect()
        }

        fn setup(operation: Operation) -> Result<(RollbackFixture, Journal, Option<Vec<u8>>)> {
            setup_with_fixture(operation, RollbackFixture::new()?)
        }

        fn setup_with_fixture(
            operation: Operation,
            fixture: RollbackFixture,
        ) -> Result<(RollbackFixture, Journal, Option<Vec<u8>>)> {
            fixture.offer(HELD, 5, true)?;
            #[cfg(unix)]
            fs::set_permissions(
                &fixture.root,
                std::os::unix::fs::PermissionsExt::from_mode(0o700),
            )?;
            let applying = operation == Operation::Apply;
            if !applying {
                fixture.apply_from_supervisor(5)?;
            }
            let state = load(&fixture.root)?;
            let envelope = applying
                .then(|| read_bytes(&release::channel_path(&fixture.feed, CHANNEL)?))
                .transpose()?;
            let (target, sequence, digest) = if let Some(envelope) = &envelope {
                let public = read_bytes(&fixture.root.join("trusted-public-key"))?;
                let channel = verify_channel(envelope, CHANNEL, &public)?;
                let manifest = release::ReleaseManifest::read(&fixture.feed, &channel)?;
                manifest.install(&fixture.root, &fixture.feed, Platform::native()?)?;
                (
                    cohort((&manifest.release, &channel).into()),
                    channel.sequence,
                    channel.manifest_sha256,
                )
            } else {
                (
                    state.previous.clone().unwrap(),
                    state.sequence,
                    state.channel_digest.clone(),
                )
            };
            let slots = Slots {
                before: planned_cohort(&state.current),
                target: planned_cohort(&target),
                previous: state.previous.as_ref().map(planned_cohort),
                accepted: AcceptedRelease {
                    sequence: state.sequence,
                    revision: state.channel_revision,
                    digest: state.channel_digest,
                    held: state.held,
                },
            };
            let plan = Plan {
                handoff: Handoff {
                    version: 1,
                    transaction_id: "a".repeat(32),
                    restart_nonce: "b".repeat(32),
                },
                install_id: "c".repeat(32),
                operation,
                channel: CHANNEL.into(),
                sequence,
                manifest_sha256: digest,
                windows: slots.clone(),
                wsl: slots,
                wsl_identity: WslIdentity {
                    distribution: "Fixture".into(),
                    uid: 1000,
                    root: "/home/fixture/install".into(),
                },
                shortcut: Shortcut {
                    before_sha256: "d".repeat(64),
                    target_sha256: "e".repeat(64),
                },
                before_updater_sha256: "d".repeat(64),
                target_updater_sha256: "e".repeat(64),
            };
            let installation = HandoffInstallation::lock(&fixture.root)?;
            let journal = Journal {
                plan,
                phase: Phase::Prepared,
                ready: None,
            };
            installation.check(&journal, host(), envelope.as_deref())?;
            if let Some(envelope) = &envelope {
                fs::write(fixture.root.join("test-signed-channel.json"), envelope)?;
            }
            Ok((fixture, journal, envelope))
        }

        #[test]
        fn handoff_retention_keeps_two_slots_and_protects_pending_or_held_versions() -> Result<()> {
            const OBSOLETE: &str = "3333333333333333333333333333333333333333";
            let (fixture, mut journal, envelope) = setup(Operation::Apply)?;
            let installation = HandoffInstallation::lock(&fixture.root)?;
            let store = installation.journal_store()?;
            let obsolete = fixture.root.join("versions").join(OBSOLETE);
            fs::create_dir(&obsolete)?;
            let transaction = journal.plan.handoff.transaction_id.clone();
            store.write(&journal)?;
            assert!(installation.prune_committed(&transaction, host()).is_err());
            assert!(obsolete.is_dir());

            journal.phase = Phase::Switching;
            store.write(&journal)?;
            installation.switch(&journal, host(), envelope.as_deref(), true)?;
            journal.phase = Phase::Committed;
            journal.ready = Some(handoff::Ready {
                handoff: journal.plan.handoff.clone(),
                install_id: journal.plan.install_id.clone(),
                windows: journal.plan.windows.target.clone(),
                wsl: journal.plan.wsl.target.clone(),
            });
            store.write(&journal)?;
            let mut current = load(&fixture.root)?;
            current.held = Some(OBSOLETE.into());
            write_json(&state_path(&fixture.root), &current)?;
            assert!(!installation.prune_committed(&transaction, host())?);
            assert!(obsolete.is_dir());

            current.held = None;
            write_json(&state_path(&fixture.root), &current)?;
            assert!(installation.prune_committed(&transaction, host())?);
            assert!(!obsolete.exists());
            assert!(fixture.root.join("versions").join(PRIOR).is_dir());
            assert!(fixture.root.join("versions").join(HELD).is_dir());
            Ok(())
        }

        #[test]
        fn handoff_fences_the_legacy_launcher_and_legacy_switches() -> Result<()> {
            let (fixture, mut journal, _) = setup(Operation::Recover)?;
            let before = fs::read(state_path(&fixture.root))?;
            journal.phase = Phase::Aborted;
            handoff::JournalStore::open(&fixture.root)?.write(&journal)?;

            assert!(launch_state(&fixture.root).is_err());
            assert!(check(&fixture.root, &fixture.feed, CHANNEL).is_err());
            assert!(apply(&fixture.root, &fixture.feed, CHANNEL, None).is_err());
            assert!(revert(&fixture.root, None).is_err());
            assert_eq!(fs::read(state_path(&fixture.root))?, before);
            Ok(())
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn handoff_wsl_pipe_reconciles_a_restarted_participant() -> Result<()> {
            use handoff::participant::{Hello, Reply, Request};
            use std::io::BufRead;

            let (fixture, mut journal, _) = setup(Operation::Recover)?;
            journal.plan.wsl_identity.root = fixture
                .root
                .to_str()
                .context("fixture path is UTF-8")?
                .into();
            // SAFETY: geteuid reads the calling process's effective user ID.
            journal.plan.wsl_identity.uid = unsafe { libc::geteuid() };
            fs::write(
                fixture.root.join("handoff-install-id"),
                &journal.plan.install_id,
            )?;
            let hello = Hello {
                plan: journal.plan.clone(),
                signed_channel: None,
            };
            let session = |requests: &[Request], distro: &str| -> Result<Vec<Reply>> {
                let mut input = serde_json::to_vec(&hello)?;
                input.push(b'\n');
                for request in requests {
                    serde_json::to_writer(&mut input, request)?;
                    input.push(b'\n');
                }
                let mut output = Vec::new();
                handoff::participant_session(&fixture.root, distro, input.as_slice(), &mut output)?;
                output
                    .as_slice()
                    .lines()
                    .map(|line| Ok(serde_json::from_str(&line?)?))
                    .collect()
            };
            let distro = &journal.plan.wsl_identity.distribution;
            assert!(session(&[Request::ReadJournal], "another-distro").is_err());
            assert!(handoff::JournalStore::open(&fixture.root)?
                .read()?
                .is_none());
            let prepared = journal.clone();
            journal.phase = Phase::Switching;
            let replies = session(
                &[
                    Request::ReadJournal,
                    Request::WriteJournal {
                        journal: Box::new(prepared),
                    },
                    Request::WriteJournal {
                        journal: Box::new(journal.clone()),
                    },
                    Request::Switch { target: true },
                    Request::CheckCohort { target: true },
                ],
                distro,
            )?;
            assert!(matches!(
                replies.get(1),
                Some(Reply::Journal { journal: None })
            ));
            let switched = load(&fixture.root)?;
            assert!(switched
                .current
                .values()
                .all(|version| version.revision == PRIOR));

            journal.phase = Phase::RollbackIntent;
            let replies = session(
                &[
                    Request::ReadJournal,
                    Request::WriteJournal {
                        journal: Box::new(journal.clone()),
                    },
                    Request::Switch { target: false },
                    Request::CheckCohort { target: false },
                ],
                distro,
            )?;
            assert!(matches!(
                replies.get(1),
                Some(Reply::Journal { journal: Some(record) }) if record.phase == Phase::Switching
            ));
            let restored = load(&fixture.root)?;
            assert!(restored
                .current
                .values()
                .all(|version| version.revision == HELD));
            assert_eq!(restored.sequence, switched.sequence);
            assert_eq!(restored.channel_digest, switched.channel_digest);
            Ok(())
        }

        #[test]
        fn handoff_schema_1_interruption_child() -> Result<()> {
            let Some(root) = std::env::var_os("FUZUKUE_HANDOFF_STATE_TEST_ROOT") else {
                return Ok(());
            };
            let root = PathBuf::from(root);
            let boundary = std::env::var("FUZUKUE_HANDOFF_STATE_TEST_BOUNDARY")?.parse()?;
            let after = std::env::var("FUZUKUE_HANDOFF_STATE_TEST_AFTER")? == "1";
            let installation = HandoffInstallation::lock(&root)?;
            let journal = installation
                .journal_store()?
                .read()?
                .context("missing handoff")?;
            let envelope = (journal.plan.operation == Operation::Apply)
                .then(|| read_bytes(&root.join("test-signed-channel.json")))
                .transpose()?;
            CUT.set(Some((boundary, after)));
            installation.switch(
                &journal,
                host(),
                envelope.as_deref(),
                journal.phase == Phase::Switching,
            )?;
            panic!("did not reach the configured state.json write");
        }

        fn interrupt(fixture: &RollbackFixture, boundary: usize, after: bool) -> Result<()> {
            let status = Command::new(std::env::current_exe()?)
                .args(["--exact", "update_channel::install::tests::handoff_state_tests::handoff_schema_1_interruption_child"])
                .env("FUZUKUE_HANDOFF_STATE_TEST_ROOT", &fixture.root)
                .env("FUZUKUE_HANDOFF_STATE_TEST_BOUNDARY", boundary.to_string())
                .env("FUZUKUE_HANDOFF_STATE_TEST_AFTER", if after { "1" } else { "0" })
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()?;
            assert_eq!(
                status.code(),
                Some(EXIT_CODE),
                "state write {boundary} after={after}"
            );
            Ok(())
        }

        #[test]
        fn handoff_schema_1_switch_and_rollback_survive_each_write() -> Result<()> {
            for operation in [Operation::Apply, Operation::Revert, Operation::Recover] {
                for rollback in [false, true] {
                    // The schema 1 transaction contains an initial record,
                    // three role-pointer writes and a final record.
                    for boundary in 0..ORDER.len() + 2 {
                        for after in [false, true] {
                            let (fixture, mut journal, envelope) = setup(operation)?;
                            let before = load(&fixture.root)?;
                            {
                                let installation = HandoffInstallation::lock(&fixture.root)?;
                                let store = installation.journal_store()?;
                                journal.phase = Phase::Switching;
                                store.write(&journal)?;
                                if rollback {
                                    installation.switch(
                                        &journal,
                                        host(),
                                        envelope.as_deref(),
                                        true,
                                    )?;
                                    installation.check_cohort(&journal.plan.windows, true)?;
                                    journal.phase = Phase::RollbackIntent;
                                    store.write(&journal)?;
                                }
                            }
                            interrupt(&fixture, boundary, after)?;
                            let interrupted = load(&fixture.root)?;
                            let installation = HandoffInstallation::lock(&fixture.root)?;
                            journal.phase = Phase::RollbackIntent;
                            installation.journal_store()?.write(&journal)?;
                            installation.check(&journal, host(), envelope.as_deref())?;
                            installation.switch(&journal, host(), envelope.as_deref(), false)?;
                            installation.switch(&journal, host(), envelope.as_deref(), false)?;
                            installation.check_cohort(&journal.plan.windows, false)?;
                            let restored = load(&fixture.root)?;
                            assert_eq!(restored.current, before.current);
                            assert_eq!(restored.previous, before.previous);
                            assert_eq!(restored.sequence, interrupted.sequence);
                            assert_eq!(restored.channel_digest, interrupted.channel_digest);
                            if operation == Operation::Apply && (rollback || boundary > 0 || after)
                            {
                                assert_eq!(restored.sequence, journal.plan.sequence);
                                assert_eq!(restored.held.as_deref(), Some(HELD));
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        #[test]
        fn handoff_schema_1_rejects_forged_channel_unplanned_state_and_changed_artifact(
        ) -> Result<()> {
            let (fixture, mut journal, envelope) = setup(Operation::Apply)?;
            let installation = HandoffInstallation::lock(&fixture.root)?;
            let store = installation.journal_store()?;
            journal.phase = Phase::Switching;
            store.write(&journal)?;
            let before = fs::read(state_path(&fixture.root))?;
            assert!(installation
                .switch(&journal, host(), Some(b"{}"), true)
                .is_err());

            let mut unexpected = load(&fixture.root)?;
            unexpected.sequence += 100;
            write_json(&state_path(&fixture.root), &unexpected)?;
            assert!(installation
                .switch(&journal, host(), envelope.as_deref(), true)
                .is_err());
            let path = Platform::native()?.files(Role::Server).remove(0);
            let selected = &journal.plan.windows.target[&Role::Server];
            fs::write(
                fixture
                    .root
                    .join("versions")
                    .join(&selected.revision)
                    .join("server")
                    .join(path),
                b"changed",
            )?;
            fs::write(state_path(&fixture.root), &before)?;
            assert!(installation
                .switch(&journal, host(), envelope.as_deref(), true)
                .is_err());
            assert_eq!(fs::read(state_path(&fixture.root))?, before);
            Ok(())
        }
    }

    #[test]
    fn update_channel_checks_every_intermediate_protocol_mix() {
        let version = |current: u32, min| Version {
            revision: current.to_string(),
            digest: String::new(),
            protocol: Protocol {
                current,
                min,
                max: current,
            },
        };
        let old = cohort(version(1u32, 1));
        let new = cohort(version(2u32, 1));
        let too_new = cohort(version(3u32, 2));
        assert_eq!(plan(&old, &new, ORDER).unwrap(), ORDER);
        assert_eq!(
            plan(&new, &old, ORDER.into_iter().rev()).unwrap(),
            [Role::Client, Role::Server, Role::Toryo]
        );
        assert!(plan(&old, &too_new, ORDER).is_err());
    }

    #[test]
    fn update_channel_excludes_mutations_while_a_launcher_has_a_lease() {
        let root = tempfile::tempdir().unwrap();
        let lease = shared(root.path()).unwrap();
        // A duplicate shares the open file description inherited across fork.
        #[cfg(unix)]
        let _inherited_shared = lease.0.try_clone().unwrap();
        assert!(exclusive(root.path()).is_err());
        drop(lease);

        let mutation = exclusive(root.path()).unwrap();
        #[cfg(unix)]
        let _inherited_exclusive = mutation.0.try_clone().unwrap();
        assert!(exclusive(root.path()).is_err());
        drop(mutation);
        assert!(exclusive(root.path()).is_ok());
    }
}
