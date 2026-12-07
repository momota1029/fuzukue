use super::*;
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

#[derive(Deserialize, Serialize)]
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

#[derive(Deserialize, Serialize)]
struct Transaction {
    kind: Change,
    order: Vec<Role>,
    next: usize,
    before: Versions,
    target: Versions,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Apply,
    Revert,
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
    let (release, source) = release::read_release(feed, &channel)?;
    release::install_release(root, &release, feed, &source, Platform::native()?)?;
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
            current: cohort((&release, &channel).into()),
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
    let state = load(root)?;
    ensure!(
        state.channel == name,
        "installation is pinned to the {} channel",
        state.channel
    );
    if let Some(transaction) = &state.transaction {
        return Ok(matches!(transaction.kind, Change::Apply));
    }
    let channel = checked_channel(root, feed, name, &state)?;
    if state.held.as_ref() == Some(&channel.revision) {
        return Ok(false);
    }
    if channel.sequence == state.sequence
        && ORDER
            .iter()
            .all(|role| state.current[role].revision == channel.revision)
    {
        return Ok(false);
    }
    let (release, _) = release::read_release(feed, &channel)?;
    check_known_revision(&state, &channel)?;
    let version = Version::from((&release, &channel));
    let target = ORDER
        .into_iter()
        .map(|role| (role, version.clone()))
        .collect();
    plan(&state.current, &target, ORDER)?;
    Ok(true)
}

fn checked_channel(root: &Path, feed: &Path, name: &str, state: &State) -> Result<Channel> {
    let key = read_bytes(&root.join("trusted-public-key"))?;
    let channel = release::read_channel(feed, name, &key)?;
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
    Ok(channel)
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

pub(super) fn apply_apps(
    root: &Path,
    feed: &Path,
    name: &str,
    toryos: &[Protocol],
) -> Result<()> {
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
    let mut state = load(root)?;
    let expected = std::env::var("FUZUKUE_UPDATE_EXPECT_SEQUENCE")
        .ok().map(|value| value.parse()).transpose()?;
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
        ensure!(expected.is_none_or(|sequence| state.sequence == sequence),
            "the interrupted transaction has a different sequence");
        match transaction.kind {
            Change::Apply => {
                ensure!(transaction.order.iter().all(|role| roles.contains(role)),
                    "resume the pending whole-installation update while its Toryo is stopped");
                check_peers(&transaction.target, peers)?;
                return finish(root, state);
            }
            Change::Revert => bail!("resume the pending manual revert first"),
        }
    }
    let channel = checked_channel(root, feed, name, state)?;
    ensure!(expected.is_none_or(|sequence| channel.sequence == sequence),
        "the signed channel no longer offers the selected sequence");
    let held = state.held.as_ref() == Some(&channel.revision);
    if channel.sequence == state.sequence
        && (held || roles.iter().all(|role| state.current[role].revision == channel.revision))
    {
        check_peers(&state.current, peers)?;
        state.failure = None;
        write_json(&state_path(root), &state)?;
        if !held {
            prune_versions(root, state);
        }
        return Ok(());
    }
    if state.held.as_ref() == Some(&channel.revision) {
        bail!("this revision is held after manual rollback");
    }
    let (release, source) = release::read_release(feed, &channel)?;
    check_known_revision(state, &channel)?;
    let version: Version = (&release, &channel).into();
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
    release::install_release(root, &release, feed, &source, Platform::native()?)?;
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
        ensure!(transaction.order.iter().all(|role| roles.contains(role)),
            "resume the pending whole-installation rollback while its Toryo is stopped");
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
        ensure!(transaction.order.iter().all(|role| roles.contains(role)),
            "revert the pending whole-installation update while its Toryo is stopped");
        &transaction.before
    } else {
        state.previous.as_ref().context("there is no previous update to revert")?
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
    if let Err(error) = fuzukue_server_protocol::update::prune_installed_versions(root, |revision| {
        state.current.values()
            .chain(state.previous.iter().flat_map(|versions| versions.values()))
            .any(|version| version.revision == revision)
    }) {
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

    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("windows-launcher.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").context("missing SystemRoot")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let updater = std::env::current_exe()?;
    loop {
        let state = load(root)?;
        let installed = installed(root, Role::Server, &state.current[&Role::Server])
            .join(WINDOWS_LAUNCHER);
        let script = if installed.is_file() {
            &installed
        } else {
            fallback
        };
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
            .args(args)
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
