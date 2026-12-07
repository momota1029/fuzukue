use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{
    negotiation::{CURRENT, LEGACY},
    signed_update::{self, Channel, Platform, Protocol, Release, Role, SCHEMA},
    update::ClientIdentity,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{BufRead as _, BufReader, Read as _, Write as _},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

#[path = "../../updater/replace.rs"]
mod replace;

pub(super) const BUILD_ID: &str = env!("FUZUKUE_CLIENT_BUILD_ID");
pub(in crate::client_push) const INIT_ARG: &str = "--initialize-client-update";
pub(in crate::client_push) const HELPER_ARG: &str = "--finish-client-update";
const READY_ENV: &str = "FUZUKUE_CLIENT_UPDATE_READY";
const ERROR_ENV: &str = "FUZUKUE_CLIENT_UPDATE_ERROR";
const PUBLIC_KEY: &str = "trusted-public-key";
const STATE: &str = "state.json";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

// The helper starts replacing the image after the process closes this pipe on exit.
static HANDOFF_PIPE: Mutex<Option<ChildStdin>> = Mutex::new(None);

#[derive(Clone, Deserialize, Serialize)]
struct Version {
    revision: String,
    digest: Option<String>,
    protocol: Protocol,
}

#[derive(Deserialize, Serialize)]
pub(super) struct State {
    schema: u32,
    pub(super) channel: String,
    pub(super) sequence: u64,
    channel_revision: String,
    channel_digest: Option<String>,
    current: BTreeMap<Role, Version>,
    previous: Option<BTreeMap<Role, Version>>,
}

impl State {
    fn read(root: &Path) -> Result<Self> {
        let state: Self = serde_json::from_slice(&fs::read(root.join(STATE))?)?;
        ensure!(
            state.schema == SCHEMA,
            "Unsupported client update state schema"
        );
        let current = state
            .current
            .get(&Role::Client)
            .context("Client update state is missing the client version")?;
        signed_update::revision(&current.revision)?;
        if let Some(previous) = state
            .previous
            .as_ref()
            .and_then(|versions| versions.get(&Role::Client))
        {
            signed_update::revision(&previous.revision)?;
        }
        Ok(state)
    }

    fn bootstrap(channel: String, sequence: u64) -> Self {
        let version = Version {
            revision: BUILD_ID.into(),
            digest: None,
            protocol: Protocol {
                current: CURRENT,
                min: LEGACY,
                max: CURRENT,
            },
        };
        Self {
            schema: SCHEMA,
            channel,
            sequence,
            channel_revision: BUILD_ID.into(),
            channel_digest: None,
            current: BTreeMap::from([(Role::Client, version)]),
            previous: None,
        }
    }

    pub(super) fn next(&self, channel: Channel, release: &Release) -> Result<Self> {
        ensure!(
            channel.sequence > self.sequence,
            "The signed release sequence must advance"
        );
        ensure!(
            release.revision != self.current[&Role::Client].revision,
            "The signed release is already installed"
        );
        Ok(Self {
            schema: SCHEMA,
            channel: self.channel.clone(),
            sequence: channel.sequence,
            channel_revision: release.revision.clone(),
            channel_digest: Some(channel.manifest_sha256.clone()),
            current: BTreeMap::from([(
                Role::Client,
                Version {
                    revision: release.revision.clone(),
                    digest: Some(channel.manifest_sha256),
                    protocol: release.protocol,
                },
            )]),
            previous: Some(self.current.clone()),
        })
    }

    fn save(&self, root: &Path) -> Result<()> {
        write_atomic(&root.join(STATE), &serde_json::to_vec(self)?)
    }
}

pub(super) struct Install {
    exe: PathBuf,
    pub(super) root: PathBuf,
}

impl Install {
    fn beside(exe: PathBuf) -> Self {
        let root = exe.with_file_name("update-install");
        Self { exe, root }
    }

    pub(super) fn open() -> Result<Self> {
        ensure!(
            std::env::var_os("FUZUKUE_UPDATE_INSTALL").is_none(),
            "Use the managed installer to update this client"
        );
        Ok(Self::beside(std::env::current_exe()?))
    }

    fn lock(&self) -> Result<File> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join("installation.lock"))?;
        lock.try_lock()
            .context("Another client update is in progress")?;
        Ok(lock)
    }

    fn backup(&self, revision: &str) -> Result<PathBuf> {
        let platform = Platform::native()?;
        Ok(self
            .root
            .join("versions")
            .join(revision)
            .join("client")
            .join(&platform.files(Role::Client)[0]))
    }

    pub(super) fn state(&self) -> Result<State> {
        let state =
            State::read(&self.root).context("Reading the client-only update installation")?;
        ensure!(
            state.current[&Role::Client].revision == BUILD_ID,
            "The running build does not match the client update state"
        );
        Ok(state)
    }

    pub(super) fn public_key(&self) -> Result<Vec<u8>> {
        fs::read(self.root.join(PUBLIC_KEY)).context("Reading the trusted update public key")
    }

    pub(super) fn launch(
        &self,
        stage: tempfile::TempPath,
        state: State,
        address: SocketAddr,
    ) -> Result<Handoff> {
        let helper = self.root.join("client-update-helper.exe");
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let (original_address, _) = crate::launch_args(args.iter().cloned())?;
        let lock = self.lock()?;
        fs::copy(&self.exe, &helper).context("Preparing the client update helper")?;
        let mut command = Command::new(helper);
        command
            .arg(HELPER_ARG)
            .arg(&self.exe)
            .arg(&stage)
            .arg(serde_json::to_string(&state)?);
        if original_address.is_none() {
            command.arg(address.to_string());
        }
        drop(lock);
        let mut child = command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Starting the client update helper")?;
        let mut ready = String::new();
        BufReader::new(child.stdout.take().expect("piped update helper stdout"))
            .read_line(&mut ready)?;
        ensure!(
            ready.trim_end() == "ready",
            "The client update helper could not prepare the restart"
        );
        let input = child.stdin.take().expect("piped update helper stdin");
        stage.keep()?;
        Ok(Handoff(input))
    }
}

pub(in crate::client_push) fn initialize(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let channel = args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .context("Expected an update channel")?;
    let sequence: u64 = args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .context("Expected an installed sequence")?
        .parse()?;
    let key = PathBuf::from(args.next().context("Expected a trusted public key file")?);
    ensure!(
        args.next().is_none(),
        "Usage: fuzukue-client --initialize-client-update CHANNEL SEQUENCE TRUSTED_PUBLIC_KEY"
    );
    ensure!(
        matches!(channel.as_str(), "dogfood" | "stable"),
        "Unknown update channel"
    );
    signed_update::revision(BUILD_ID)?;
    let key = fs::read(key)?;
    ensure!(key.len() == 32, "Expected a raw Ed25519 public key");
    let install = Install::open()?;
    fs::create_dir_all(&install.root)?;
    let _lock = install.lock()?;
    ensure!(
        !install.root.join(STATE).exists(),
        "Client update installation is already initialized"
    );
    write_atomic(&install.root.join(PUBLIC_KEY), &key)?;
    State::bootstrap(channel, sequence).save(&install.root)
}

pub(super) fn identity() -> Result<ClientIdentity> {
    let root = match std::env::var_os("FUZUKUE_UPDATE_INSTALL") {
        Some(root) => PathBuf::from(root),
        None => Install::open()?.root,
    };
    let state = State::read(&root).ok();
    Ok(ClientIdentity {
        platform: Platform::native()?,
        sequence: state.as_ref().map_or(0, |state| state.sequence),
        revision: state.map_or_else(
            || BUILD_ID.into(),
            |state| state.current[&Role::Client].revision.clone(),
        ),
        build_id: BUILD_ID.into(),
    })
}

pub(super) struct Handoff(ChildStdin);

impl Handoff {
    pub(super) fn release(mut self) -> Result<()> {
        let mut pipe = HANDOFF_PIPE.lock().expect("update handoff lock");
        ensure!(
            pipe.is_none(),
            "A client restart has already been requested"
        );
        self.0.write_all(b"1")?;
        *pipe = Some(self.0);
        Ok(())
    }
}

pub(in crate::client_push) fn helper(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let exe = PathBuf::from(args.next().context("Missing client executable path")?);
    let stage = PathBuf::from(args.next().context("Missing staged client executable")?);
    let state: State = serde_json::from_str(
        &args
            .next()
            .and_then(|arg| arg.into_string().ok())
            .context("Missing target update state")?,
    )?;
    let install = Install::beside(exe);
    let result = (|| {
        // The original process waits for this acknowledgement before it will exit.
        let _lock = install.lock()?;
        let current = install.state()?;
        ensure!(
            state.sequence > current.sequence,
            "Staged client release is no longer newer"
        );
        let backup = install.backup(BUILD_ID)?;
        fs::create_dir_all(backup.parent().context("Missing rollback directory")?)?;
        let health = stage.with_extension("health");
        println!("ready");
        std::io::stdout().flush()?;
        let mut input = std::io::stdin().lock();
        let mut permission = [0];
        if input.read(&mut permission)? == 0 {
            return Ok(());
        }
        ensure!(
            permission == [b'1'],
            "Missing consent to restart the client"
        );
        while input.read(&mut permission)? != 0 {}

        let args: Vec<_> = args.collect();
        let restart = |executable: &Path| {
            let mut command = Command::new(executable);
            command
                .args(&args)
                .env_remove(READY_ENV)
                .env_remove(ERROR_ENV);
            command
        };
        let result = replace::replace_with(&install.exe, &stage, &backup, || {
            let mut child = restart(&install.exe).env(READY_ENV, &health).spawn()?;
            let result = (|| {
                let expected = &state.current[&Role::Client].revision;
                let deadline = Instant::now() + STARTUP_TIMEOUT;
                loop {
                    ensure!(
                        child.try_wait()?.is_none(),
                        "Updated client exited before connecting"
                    );
                    match fs::read_to_string(&health) {
                        Ok(build_id) => {
                            ensure!(
                                &build_id == expected,
                                "Updated client reported a different build ID"
                            );
                            break;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                    }
                    ensure!(
                        Instant::now() < deadline,
                        "Updated client did not connect after restarting"
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                state.save(&install.root)
            })();
            if result.is_err() {
                let _ = child.kill();
                child.wait()?;
            }
            result
        });
        let _ = fs::remove_file(health);
        if let Err(error) = result {
            let previous = if error.is::<replace::RestoreFailure>() {
                &backup
            } else {
                &install.exe
            };
            restart(previous)
                .env(ERROR_ENV, format!("{error:#}"))
                .spawn()
                .context("Restarting the previous client")?;
        } else if let Some(previous) = current
            .previous
            .as_ref()
            .and_then(|versions| versions.get(&Role::Client))
        {
            if previous.revision != BUILD_ID {
                let _ = fs::remove_file(install.backup(&previous.revision)?);
            }
        }
        Ok(())
    })();
    let _ = fs::remove_file(stage);
    result
}

pub(super) fn connected() -> Result<()> {
    if let Some(path) = std::env::var_os(READY_ENV) {
        write_atomic(Path::new(&path), BUILD_ID.as_bytes())?;
    }
    Ok(())
}

pub(super) fn startup_error() -> Option<String> {
    std::env::var(ERROR_ENV).ok()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing update directory")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_trial_restores_executable_and_keeps_installed_sequence() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let install = Install::beside(directory.path().join("fuzukue-client.exe"));
        fs::create_dir_all(&install.root)?;
        let mut original = State::bootstrap("dogfood".into(), 7);
        original.current.get_mut(&Role::Client).unwrap().revision = "a".repeat(40);
        original.save(&install.root)?;
        let stage = install.root.join("staged");
        let backup = install.exe.with_extension("old");
        fs::write(&install.exe, b"old client")?;
        fs::write(&stage, b"new client")?;
        let result = replace::replace_with(&install.exe, &stage, &backup, || {
            assert_eq!(fs::read(&install.exe)?, b"new client");
            anyhow::bail!("client startup failed")
        });
        assert_eq!(result.unwrap_err().to_string(), "client startup failed");
        assert_eq!(fs::read(&install.exe)?, b"old client");
        assert_eq!(State::read(&install.root)?.sequence, 7);
        Ok(())
    }
}
