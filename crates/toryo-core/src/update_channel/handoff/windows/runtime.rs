//! Native server-side preparation for a stopped-installation handoff.

use super::{wsl, Journal, Operation, Plan, WslIdentity, SHORTCUT};
use crate::update_channel::{
    atomic_write,
    handoff::{
        probe,
        store::{check_directory, check_file},
        Cohort, Host, Phase, Shortcut, Slots,
    },
    installed_feed, read_bytes, read_json, status, HandoffInstallation, StagedApply,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{
    signed_update::{hash, Role},
    updater::{Acknowledgement, Handoff, EXECUTABLE, HANDOFF_VERSION},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    net::SocketAddr,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(super) const WSL_IDENTITY: &str = "handoff-wsl.json";
pub(super) const SERVER_READY: &str = "native-server-ready.json";

struct StagedPlan {
    operation: Operation,
    channel: String,
    sequence: u64,
    digest: String,
    windows: Slots,
    wsl: Slots,
    signed_channel: Option<String>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServerReady {
    pub install_id: String,
    pub revision: String,
    pub address: SocketAddr,
    pub pid: u32,
}

/// The Windows server holds this lease until the runtime and its workers stop.
pub struct NativeRuntime {
    root: PathBuf,
    installation: HandoffInstallation,
    current: Cohort,
    id: String,
    wsl: WslIdentity,
    _legacy_session: Option<File>,
}

impl NativeRuntime {
    pub fn open(root: &Path) -> Result<Self> {
        ensure!(
            probe::native_orchestration_enabled(root)?,
            "native orchestration has not been enabled for this installation"
        );
        let legacy_session = legacy_home(root)
            .map(|home| {
                check_directory(home)?;
                check_file(&home.join("self-update.json"))?;
                let path = home.join("self-update-session.lock");
                match fs::symlink_metadata(&path) {
                    Ok(_) => check_file(&path)?,
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(0)
                    .open(path)
                    .context("the legacy Windows session still owns this profile")
            })
            .transpose()?;
        let installation = HandoffInstallation::lock(root)?;
        let current = installation.current_cohort()?;
        let id = probe::install_id(root)?;
        let wsl_path = root.join(WSL_IDENTITY);
        check_file(&wsl_path)?;
        let wsl = read_json(&wsl_path)?;
        Ok(Self {
            root: root.to_owned(),
            installation,
            current,
            id,
            wsl,
            _legacy_session: legacy_session,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn server_home(&self) -> PathBuf {
        self.legacy_home().unwrap_or(&self.root).join("server")
    }

    pub fn routes_file(&self) -> Option<PathBuf> {
        self.legacy_home()
            .map(|home| home.join("worker-routes.toml"))
    }

    pub(super) fn windows_management(&self) -> PathBuf {
        self.legacy_home().map_or_else(
            || self.root.join("native-worker"),
            |home| home.join("windows/toryo"),
        )
    }

    fn legacy_home(&self) -> Option<&Path> {
        legacy_home(&self.root)
    }

    pub fn install_id(&self) -> &str {
        &self.id
    }

    pub fn revision(&self) -> &str {
        &self.current[&Role::Server].revision
    }

    pub fn executable(&self, role: Role, file: &str) -> PathBuf {
        executable(&self.root, &self.current, role, file)
    }

    pub fn wsl_identity(&self) -> &WslIdentity {
        &self.wsl
    }

    pub fn verify_server(&self) -> Result<()> {
        // SAFETY: This API inspects the current process console without changing it.
        let console = unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() };
        ensure!(
            console.is_null(),
            "native server must start without an attached console"
        );
        ensure!(
            fs::canonicalize(std::env::current_exe()?)?
                == fs::canonicalize(self.executable(Role::Server, "fuzukue-server.exe"))?,
            "server executable is outside the selected signed installation"
        );
        Ok(())
    }

    pub fn publish_ready(&self, address: SocketAddr) -> Result<()> {
        ensure!(
            address.ip().is_loopback() && address.port() != 0,
            "invalid local server listener"
        );
        crate::update_channel::write_json(
            &self.root.join(SERVER_READY),
            &ServerReady {
                install_id: self.id.clone(),
                revision: self.revision().to_owned(),
                address,
                pid: std::process::id(),
            },
        )
    }

    pub fn clear_ready(&self) -> Result<()> {
        match fs::remove_file(self.root.join(SERVER_READY)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Verify the Linux artifact using the same signed release that selected
    /// the Windows runtime before using it through the enrolled distribution.
    pub(super) fn wsl_worker(&self, run: &str, host: &str) -> Result<(Command, String, String)> {
        let version = &self.current[&Role::Toryo];
        let bridge = self.linux_toryo(version, "toryo-server")?;
        let toryo = self.linux_toryo(version, "toryo")?;
        let prefix = wsl::system_wsl(&self.wsl)?;
        let user = prefix.output(
            &["/usr/bin/id", "-un"],
            Instant::now() + Duration::from_secs(10),
        )?;
        let user = user.trim().to_owned();
        ensure!(
            !user.is_empty() && !user.starts_with('-'),
            "invalid WSL runtime user"
        );
        let journal = self
            .installation
            .journal_store()?
            .read()?
            .map(|journal| (journal.plan.handoff, journal.phase));
        let journal = serde_json::to_string(&journal)?;
        let mut command = prefix.command();
        command.args([
            &toryo,
            "update",
            "handoff-worker",
            &self.wsl.root,
            &self.id,
            run,
            host,
            &version.revision,
            &journal,
        ]);
        Ok((command, bridge, user))
    }

    fn linux_toryo(
        &self,
        version: &crate::update_channel::handoff::Version,
        name: &str,
    ) -> Result<String> {
        check_wsl_identity(&self.wsl)?;
        let path = format!(
            "{}/versions/{}/toryo/{name}",
            self.wsl.root, version.revision
        );
        let digest = self.installation.wsl_toryo_digest(version, name)?;
        let prefix = wsl::system_wsl(&self.wsl)?;
        wsl::verify_program(
            &prefix,
            &path,
            &digest,
            self.wsl.uid,
            Instant::now() + Duration::from_secs(30),
        )?;
        Ok(path)
    }

    /// Prune only after the Linux installation confirms the same durable commit.
    pub fn prune_committed(&self) -> Result<()> {
        let Some(journal) = self.installation.journal_store()?.read()? else {
            return Ok(());
        };
        if journal.phase != Phase::Committed || journal.plan.operation != Operation::Apply {
            return Ok(());
        }
        let toryo = self.linux_toryo(&self.current[&Role::Toryo], "toryo")?;
        let transaction = &journal.plan.handoff.transaction_id;
        wsl::system_wsl(&self.wsl)?.output(
            &[
                &toryo,
                "update",
                "handoff-prune",
                &self.wsl.root,
                &self.id,
                transaction,
            ],
            Instant::now() + Duration::from_secs(30),
        )?;
        self.installation
            .prune_committed(transaction, Host::Windows)?;
        Ok(())
    }

    /// Select the currently offered signed sequence for an unpinned update request.
    pub fn offered_sequence(&self) -> Result<u64> {
        let installed = status(&self.root)?;
        let feed = installed_feed(&self.root, &installed.channel);
        let public = self.root.join("trusted-public-key");
        check_file(&public)?;
        let offer = crate::update_channel::release::read_channel(
            &feed,
            &installed.channel,
            &read_bytes(&public)?,
        )?;
        ensure!(
            installed.phase != fuzukue_server_protocol::update::Phase::Reverted
                || installed.detail.as_deref() != Some(offer.revision.as_str()),
            "the offered revision is held; a higher signed sequence requires explicit selection"
        );
        Ok(offer.sequence)
    }

    /// Stage the selected release on both hosts, persist the plan, and wait for
    /// a matching receipt. The caller releases its lease only after receipt.
    pub fn update(&self, sequence: u64) -> Result<Child> {
        let channel = status(&self.root)?.channel;
        let feed = installed_feed(&self.root, &channel);
        let local = self.installation.stage_apply(&feed, sequence)?;
        let linux_toryo = self.linux_toryo(&local.slots.before[&Role::Toryo], "toryo")?;
        let wsl = wsl::system_wsl(&self.wsl)?;
        let linux_feed = wsl.feed_path(&feed, Instant::now() + Duration::from_secs(10))?;
        let remote: StagedApply = serde_json::from_str(&wsl.output(
            &[
                &linux_toryo,
                "update",
                "handoff-stage",
                &self.wsl.root,
                &self.id,
                &linux_feed,
                &sequence.to_string(),
            ],
            Instant::now() + Duration::from_secs(300),
        )?)?;
        ensure!(
            remote.slots.target == local.slots.target
                && local.slots.before[&Role::Server]
                    .protocol
                    .compatible(remote.slots.before[&Role::Toryo].protocol)
                && remote.channel == local.channel
                && remote.sequence == sequence
                && remote.signed_channel == local.signed_channel,
            "Windows and WSL staged different signed release selections"
        );

        self.handoff(StagedPlan {
            operation: Operation::Apply,
            channel,
            sequence,
            digest: local.slots.target[&Role::Server].digest.clone(),
            windows: local.slots,
            wsl: remote.slots,
            signed_channel: Some(local.signed_channel),
        })
    }

    /// Restore the previous verified installation on both hosts.
    pub fn previous(&self, operation: Operation) -> Result<Child> {
        ensure!(
            matches!(operation, Operation::Revert | Operation::Recover),
            "invalid previous-slot operation"
        );
        let windows = self.installation.stage_previous()?;
        let toryo = self.linux_toryo(&windows.before[&Role::Toryo], "toryo")?;
        let wsl: Slots = serde_json::from_str(&wsl::system_wsl(&self.wsl)?.output(
            &[&toryo, "update", "handoff-stage", &self.wsl.root, &self.id],
            Instant::now() + Duration::from_secs(60),
        )?)?;
        ensure!(
            windows.target[&Role::Server]
                .protocol
                .compatible(wsl.target[&Role::Toryo].protocol),
            "retained Windows and WSL releases have incompatible protocols"
        );
        self.handoff(StagedPlan {
            operation,
            channel: status(&self.root)?.channel,
            sequence: windows.accepted.sequence,
            digest: windows.accepted.digest.clone(),
            windows,
            wsl,
            signed_channel: None,
        })
    }

    fn handoff(&self, staged: StagedPlan) -> Result<Child> {
        let before = self.root.join(SHORTCUT);
        check_file(&before)?;
        let before_client = executable(
            &self.root,
            &staged.windows.before,
            Role::Client,
            "fuzukue-client.exe",
        );
        super::shortcut::verify(&before, &self.root, &before_client)?;
        let before = read_bytes(&before)?;
        let client = executable(
            &self.root,
            &staged.windows.target,
            Role::Client,
            "fuzukue-client.exe",
        );
        let target = super::shortcut::create(&self.root, &client)?;
        let current_payload = self
            .installation
            .updater_payload(&staged.windows.before[&Role::Server])?;
        let target_payload = self
            .installation
            .updater_payload(&staged.windows.target[&Role::Server])?;
        let plan = Plan {
            handoff: Handoff {
                version: HANDOFF_VERSION,
                transaction_id: new_id()?,
                restart_nonce: new_id()?,
            },
            install_id: self.id.clone(),
            operation: staged.operation,
            channel: staged.channel,
            sequence: staged.sequence,
            manifest_sha256: staged.digest,
            windows: staged.windows,
            wsl: staged.wsl,
            wsl_identity: self.wsl.clone(),
            shortcut: Shortcut {
                before_sha256: hash(&before),
                target_sha256: hash(&target),
            },
            before_updater_sha256: hash(&current_payload),
            target_updater_sha256: hash(&target_payload),
        };
        let journal = Journal {
            plan,
            phase: Phase::Prepared,
            ready: None,
        };
        self.installation.check(
            &journal,
            Host::Windows,
            staged.signed_channel.as_deref().map(str::as_bytes),
        )?;
        let updater =
            materialize_updater(&self.root, &journal.plan.windows.before, &current_payload)?;
        atomic_write(&self.root.join("handoff-shortcut.before.lnk"), &before)?;
        atomic_write(&self.root.join("handoff-shortcut.target.lnk"), &target)?;
        if let Some(envelope) = staged.signed_channel {
            atomic_write(&self.root.join("handoff-channel.json"), envelope.as_bytes())?;
        }
        self.installation.journal_store()?.write(&journal)?;
        let mode = match staged.operation {
            Operation::Apply => "--apply",
            Operation::Revert => "--revert",
            Operation::Recover => "--recover",
        };
        let mut child = start_updater(&self.root, &updater, mode, &journal.plan.handoff)?;
        let wait = (|| {
            let signal = self.root.join("native-close-clients");
            atomic_write(&signal, journal.plan.handoff.transaction_id.as_bytes())?;
            let lease = super::client::wait_for_clients(
                &self.root,
                &before_client,
                Duration::from_secs(45),
            )?;
            fs::remove_file(signal)?;
            Ok(lease)
        })();
        match wait {
            Ok(_closed_clients) => Ok(child),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }
}

fn legacy_home(root: &Path) -> Option<&Path> {
    let parent = root.parent()?;
    (root
        .file_name()
        .is_some_and(|name| name == "update-install")
        && parent.join("self-update.json").is_file())
    .then_some(parent)
}

pub(super) fn worker_actor<'a>(root: &Path, route_host: &'a str) -> &'a str {
    if legacy_home(root).is_some() {
        // The legacy supervisor used this owner on both hosts. The route host
        // names identify server routes and were never workspace owners.
        "fuzukue-dogfood"
    } else {
        route_host
    }
}

pub(super) fn executable(root: &Path, cohort: &Cohort, role: Role, file: &str) -> PathBuf {
    root.join("versions")
        .join(&cohort[&role].revision)
        .join(role.name())
        .join(file)
}

pub(super) fn restart_client(root: &Path) -> Result<()> {
    let cohort = HandoffInstallation::client_launch_cohort(root)?;
    let client = executable(root, &cohort, Role::Client, "fuzukue-client.exe");
    Command::new(client)
        .arg("--local-install")
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW)
        .env_remove("FUZUKUE_UPDATE_INSTALL")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("restart the selected client after handoff")?;
    Ok(())
}

pub(super) fn check_wsl_identity(identity: &WslIdentity) -> Result<()> {
    ensure!(
        !identity.distribution.is_empty()
            && !identity.distribution.starts_with('-')
            && !identity
                .distribution
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\\' | '/' | ':'))
            && identity.root.starts_with('/')
            && identity.root[1..].split('/').all(|part| {
                !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control)
            }),
        "invalid WSL enrollment identity"
    );
    Ok(())
}

pub(super) fn new_id() -> Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("could not generate a handoff identifier"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn materialize_updater(root: &Path, cohort: &Cohort, payload: &[u8]) -> Result<PathBuf> {
    let updater = executable(root, cohort, Role::Server, EXECUTABLE);
    check_directory(updater.parent().context("missing updater directory")?)?;
    match fs::symlink_metadata(&updater) {
        Err(error) if error.kind() == ErrorKind::NotFound => atomic_write(&updater, payload)?,
        Err(error) => return Err(error).context("inspect versioned updater"),
        Ok(_) => {}
    }
    check_file(&updater)?;
    let mut installed = Vec::new();
    File::open(&updater)?
        .take(fuzukue_server_protocol::updater::MAX_OVERLAY_BYTES + 1)
        .read_to_end(&mut installed)?;
    ensure!(
        installed == payload,
        "versioned updater differs from the signed carrier"
    );
    Ok(updater)
}

pub(super) fn start_updater(
    root: &Path,
    updater: &Path,
    mode: &str,
    request: &Handoff,
) -> Result<Child> {
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("native-updater.log"))?;
    let mut child = Command::new(updater)
        .args([mode, "--install-root"])
        .arg(root)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()
        .context("start verified updater")?;
    let result = (|| {
        let mut input = child.stdin.take().context("missing updater request pipe")?;
        let output = child
            .stdout
            .take()
            .context("missing updater receipt pipe")?;
        let request = request.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = (|| {
                serde_json::to_writer(&mut input, &request)?;
                input.flush()?;
                drop(input);
                Acknowledgement::check(&request, output)
            })();
            let _ = tx.send(result);
        });
        rx.recv_timeout(Duration::from_secs(30))
            .context("waiting for updater receipt")?
    })();
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorId, Error, RunSettings, ToryoCore};

    #[test]
    fn legacy_native_workers_keep_access_to_existing_projects() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let installation = fixture.path().join("update-install");
        fs::create_dir(&installation)?;
        fs::write(fixture.path().join("self-update.json"), "{}")?;
        let project = fixture.path().join("project");
        fs::create_dir(&project)?;
        ensure!(crate::git::read_command(&project)
            .args(["init", "--quiet"])
            .status()?
            .success());
        fs::write(project.join("legacy.txt"), "legacy workspace")?;

        let core = ToryoCore::open(fixture.path().join("toryo"))?;
        let legacy_owner = ActorId("fuzukue-dogfood".into());
        let workspace = core.register_workspace(
            &legacy_owner,
            &"register-legacy-project".into(),
            &project,
            RunSettings::default(),
        )?.accepted;
        for host in ["dogfood-wsl", "dogfood-windows"] {
            assert!(matches!(
                core.list_files(&ActorId(host.into()), &workspace.id, ""),
                Err(Error::Forbidden)
            ));
            let actor = ActorId(worker_actor(&installation, host).into());
            assert!(core.list_files(&actor, &workspace.id, "")?
                .iter()
                .any(|file| file.name == "legacy.txt"));
            assert_eq!(worker_actor(&fixture.path().join("fresh"), host), host);
        }
        Ok(())
    }
}
