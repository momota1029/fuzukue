//! Fixed-path Dev switch. No feed, URL, path or launch command comes from the
//! wire. The helper needs fresh authenticated metadata even after consent.
use super::{install, Current};
use crate::{remote_enrollment, wire::WireStream};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::enrollment::{
    dev::{self, digest, CLIENT, HELPER},
    storage, Settings, DELIVERY_TIMEOUT, IO_TIMEOUT,
};
use serde::{Deserialize, Serialize};
use smol::{io::AsyncReadExt, net::TcpStream};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio_util::compat::FuturesAsyncReadCompatExt;

const STARTUP: Duration = Duration::from_secs(60);
const NEXT: &str = "dev-client.next";
const PREVIOUS: &str = "dev-client.previous";
const JOURNAL: &str = "dev-switch.bin";
static TRIAL: AtomicBool = AtomicBool::new(false);
static RESTORED: AtomicBool = AtomicBool::new(false);

async fn bounded<T>(
    duration: Duration,
    task: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    smol::future::race(task, async {
        smol::Timer::after(duration).await;
        bail!("Dev transfer timed out")
    })
    .await
}

pub(super) async fn connect(address: SocketAddr) -> Result<Box<dyn WireStream>> {
    bounded(IO_TIMEOUT, async {
        let remote = remote_enrollment::configured().context("No Dev enrollment")?;
        remote.wait(address).await?;
        let socket = TcpStream::connect(address).await?;
        socket.set_nodelay(true)?;
        remote.stream(socket).await
    })
    .await
}

pub(super) async fn control(
    stream: &mut Box<dyn WireStream>,
    request: &dev::control::Control,
) -> Result<(Current, dev::control::Progress)> {
    bounded(
        Duration::from_millis(3500),
        dev::control::exchange(&mut stream.compat(), request),
    )
    .await
}

pub(super) async fn poll(
    address: SocketAddr,
    stream: &mut Box<dyn WireStream>,
) -> Result<(Current, dev::control::Progress)> {
    if let Ok(snapshot) = control(stream, &dev::control::Control::PollDetails {}).await {
        return Ok(snapshot);
    }
    // Older relays reject unknown operations. Retry only a read-only poll.
    control(
        &mut connect(address).await?,
        &dev::control::Control::Poll {},
    )
    .await
}

pub(super) async fn progress(address: SocketAddr) -> Result<(Current, dev::control::Progress)> {
    poll(address, &mut connect(address).await?).await
}

pub(super) async fn poll_jobs(address: SocketAddr) -> Result<(Current, dev::control::Progress)> {
    bounded(Duration::from_millis(500), async {
        control(&mut connect(address).await?, &dev::control::Control::PollJobs {}).await
    }).await
}

async fn open(
    address: SocketAddr,
    fetch: Option<&Current>,
) -> Result<(Current, Box<dyn WireStream>)> {
    bounded(IO_TIMEOUT, async {
        let mut stream = connect(address).await?;
        let image = dev::request(&mut (&mut stream).compat(), fetch).await?;
        Ok((image, stream))
    })
    .await
}

pub(super) async fn current(address: SocketAddr) -> Result<Current> {
    Ok(open(address, None).await?.0)
}

// Run on a blocking worker. Never buffer an entire executable in the UI.
async fn download(
    mut stream: impl smol::io::AsyncRead + Unpin,
    expected: &Current,
    root: &Path,
) -> Result<tempfile::NamedTempFile> {
    expected.validate()?;
    let mut stage = tempfile::NamedTempFile::new_in(root)?;
    let mut buffer = vec![0; 64 * 1024];
    let mut remaining = expected.size;
    loop {
        let count = stream.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        remaining = remaining
            .checked_sub(count as u64)
            .context("Oversized Dev image")?;
        stage.write_all(&buffer[..count])?;
    }
    ensure!(remaining == 0, "Interrupted Dev download");
    stage.as_file().sync_all()?;
    expected.verify(stage.path())?;
    Ok(stage)
}

fn lock(root: &Path) -> Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("dev-switch.lock"))?;
    lock.try_lock().context("Dev switch in progress")?;
    Ok(lock)
}

// Independent launches do not share GPUI's window list. Every live
// process holds its own file. A crashed process leaves an unlocked file.
static WINDOW: std::sync::OnceLock<File> = std::sync::OnceLock::new();

fn register_window(root: &Path) -> Result<()> {
    let file = File::create(root.join(format!("dev-window-{}", std::process::id())))?;
    file.try_lock()?;
    WINDOW
        .set(file)
        .map_err(|_| anyhow::anyhow!("Duplicate Dev registration"))
}

fn check_windows(root: &Path, cleanup: bool) -> Result<()> {
    let ours = format!("dev-window-{}", std::process::id());
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != ours.as_str()
            && name
                .to_string_lossy()
                .strip_prefix("dev-window-")
                .is_some_and(|id| id.parse::<u32>().is_ok())
        {
            let file = File::open(entry.path())?;
            file.try_lock()?;
            // Only the switch lock excludes a concurrent registration
            // between File::create and try_lock. UI polls must be read-only.
            if cleanup {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

pub(super) fn other_windows() -> bool {
    directory()
        .and_then(|root| check_windows(&root, false))
        .is_err()
}

pub(super) fn reserve_window() -> Result<File> {
    let root = directory()?;
    let guard = lock(&root)?;
    check_windows(&root, true).context("Another Dev client is open")?;
    Ok(guard)
}

fn directory() -> Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .context("Missing Dev folder")?
        .to_owned())
}

fn start(root: &Path, name: &str) -> Command {
    let mut command = Command::new(root.join(name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command.current_dir(root);
    command
}

fn ready(child: &mut Child, timeout: Duration) -> Result<()> {
    let mut output = child.stdout.take().context("Missing Dev health pipe")?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut byte = [0];
        let _ = tx.send(output.read_exact(&mut byte).map(|_| byte));
    });
    ensure!(
        rx.recv_timeout(timeout)?? == [1] && child.try_wait()?.is_none(),
        "Dev client did not acknowledge startup"
    );
    Ok(())
}

fn acknowledge() -> Result<()> {
    let mut output = std::io::stdout().lock();
    output.write_all(&[1])?;
    output.flush()?;
    Ok(())
}

pub(super) fn prepare(address: SocketAddr, expected: Current) -> Result<install::Handoff> {
    let root = directory()?;
    let guard = reserve_window()?;
    ensure!(!root.join(JOURNAL).try_exists()?, "Unfinished Dev switch");
    let stage = smol::block_on(async {
        let (_, stream) = open(address, Some(&expected)).await?;
        bounded(DELIVERY_TIMEOUT, download(stream, &expected, &root)).await
    })?;
    let exe = root.join(CLIENT);
    let helper = tempfile::NamedTempFile::new_in(&root)?;
    fs::copy(&exe, helper.path())?;
    helper.as_file().sync_all()?;
    ensure!(digest(helper.path())? == digest(&exe)?, "Wrong Dev helper");
    drop(helper.persist(root.join(HELPER))?);
    drop(stage.persist(root.join(NEXT))?);
    let mut child = start(&root, HELPER)
        .arg("--dev-switch")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().context("Missing Dev helper input")?;
    drop(guard);
    writeln!(input, "{}", serde_json::to_string(&expected)?)?;
    if let Err(error) = ready(&mut child, STARTUP) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    // Dropping without release (new work, stale offer, closed view) is abort.
    Ok(install::Handoff(input))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trial {
    previous: String,
    target: Current,
}

impl Trial {
    fn save(&self, root: &Path) -> Result<()> {
        let device = Settings::load(&root.join("identity"))?;
        let bytes = storage::protect(&serde_json::to_vec(self)?, &device.delivery)?;
        install::write_atomic(&root.join(JOURNAL), &bytes)
    }

    fn read(root: &Path) -> Result<Self> {
        let device = Settings::load(&root.join("identity"))?;
        let bytes = storage::read_small(&root.join(JOURNAL), 8192)?;
        let trial: Self = serde_json::from_slice(&storage::unprotect(&bytes, &device.delivery)?)?;
        trial.target.validate()?;
        Ok(trial)
    }

    fn restore(&self, root: &Path) -> Result<()> {
        let exe = root.join(CLIENT);
        let hash = digest(&exe)?;
        if hash != self.previous {
            ensure!(hash == self.target.sha256, "Dev installation changed");
            let backup = root.join(PREVIOUS);
            ensure!(digest(&backup)? == self.previous, "Wrong Dev backup");
            install::replace::replace(&backup, &exe)?;
        }
        ensure!(
            digest(&exe)? == self.previous,
            "Could not restore Dev client"
        );
        fs::remove_file(root.join(JOURNAL))?;
        Ok(())
    }

    fn switch(&self, root: &Path, check: impl FnOnce() -> Result<()>) -> Result<()> {
        let exe = root.join(CLIENT);
        let stage = root.join(NEXT);
        ensure!(
            digest(&exe)? == self.previous,
            "Installed Dev client changed"
        );
        self.target.verify(&stage)?;
        install::replace::replace_with(&exe, &stage, &root.join(PREVIOUS), || {
            self.target.verify(&exe)?;
            check()
        })
    }
}

fn launch_trial(root: &Path, address: SocketAddr, target: &Current) -> Result<()> {
    let mut child = start(root, CLIENT)
        .arg("--dev-trial")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    supervise_trial(root, &mut child, STARTUP, || {
        ensure!(
            smol::block_on(current(address))? == *target,
            "Dev host switched during trial"
        );
        Ok(())
    })
}

fn supervise_trial(
    root: &Path,
    child: &mut Child,
    timeout: Duration,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let check = (|| {
        ready(child, timeout)?;
        recheck()?;
        ensure!(child.try_wait()?.is_none(), "Dev trial exited");
        fs::remove_file(root.join(JOURNAL))?;
        child
            .stdin
            .take()
            .context("Missing trial input")?
            .write_all(&[1])?;
        Ok(())
    })();
    if check.is_err() {
        // Only the trial is ours. It cannot enter the editor before the ack.
        let _ = child.kill();
        child.wait()?;
    }
    check
}

fn consent(mut input: impl Read) -> Result<bool> {
    let mut permission = [0];
    if input.read(&mut permission)? == 0 {
        return Ok(false);
    }
    ensure!(
        permission == [b'1'] && input.read(&mut permission)? == 0,
        "Missing Dev restart consent"
    );
    Ok(true)
}

fn helper(root: &Path) -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut line = String::new();
    (&mut input).take(2048).read_line(&mut line)?;
    let expected: Current = serde_json::from_str(&line)?;
    // The parent writes this frame only after releasing its staging lock.
    let guard = lock(root)?;
    ensure!(!root.join(JOURNAL).try_exists()?, "Unfinished Dev switch");
    let address = remote_enrollment::initialize(None)?.context("Missing Dev endpoint")?;
    expected.verify(&root.join(NEXT))?;
    let previous = digest(&root.join(HELPER))?;
    ensure!(previous == digest(&root.join(CLIENT))?, "Wrong Dev helper");
    ensure!(
        smol::block_on(current(address))? == expected,
        "Dev offer expired"
    );
    acknowledge()?;
    if !consent(input)? {
        let _ = fs::remove_file(root.join(NEXT));
        return Ok(());
    }
    let trial = Trial {
        previous,
        target: expected,
    };
    let result = (|| {
        ensure!(
            smol::block_on(current(address))? == trial.target,
            "Stale Dev offer"
        );
        trial.save(root)?;
        trial.switch(root, || launch_trial(root, address, &trial.target))
    })();
    let _ = fs::remove_file(root.join(NEXT));
    if let Err(error) = result {
        eprintln!("Dev switch failed: {error:#}");
        if root.join(JOURNAL).try_exists()? {
            trial.restore(root)?;
        }
        ensure!(
            digest(&root.join(CLIENT))? == trial.previous,
            "Dev recovery required"
        );
        drop(guard);
        start(root, CLIENT).arg("--dev-restored").spawn()?;
    }
    Ok(())
}

// provision::client has already fixed the directory, stripped inherited flags,
// validated the device key and restricted each image to its own argument list.
pub(crate) fn startup(arg: Option<OsString>) -> Result<bool> {
    let root = directory()?;
    match arg.as_deref().and_then(|s| s.to_str()) {
        Some("--dev-switch") => {
            helper(&root)?;
            return Ok(true);
        }
        Some("--dev-restore") => {
            let guard = lock(&root)?;
            let trial = Trial::read(&root)?;
            ensure!(
                digest(&root.join(HELPER))? == trial.previous,
                "Wrong recovery helper"
            );
            trial.restore(&root)?;
            drop(guard);
            start(&root, CLIENT).arg("--dev-restored").spawn()?;
            return Ok(true);
        }
        Some("--dev-trial") => {
            let trial = Trial::read(&root)?;
            ensure!(
                trial.target.commit == install::BUILD_ID,
                "Wrong Dev build ID"
            );
            trial.target.verify(&root.join(CLIENT))?;
            register_window(&root)?;
            TRIAL.store(true, Ordering::Release);
            return Ok(false);
        }
        Some("--dev-restored") => RESTORED.store(true, Ordering::Release),
        None => {}
        _ => bail!("Unknown Dev client command"),
    }
    let guard = lock(&root)?;
    if root.join(JOURNAL).try_exists()? {
        let trial = Trial::read(&root)?;
        ensure!(
            digest(&root.join(HELPER))? == trial.previous,
            "Wrong recovery helper"
        );
        drop(guard);
        start(&root, HELPER).arg("--dev-restore").spawn()?;
        return Ok(true);
    }
    register_window(&root)?;
    Ok(false)
}

pub(crate) fn restored() -> bool {
    RESTORED.load(Ordering::Acquire)
}

// Only called by the real launcher after the enrolled Hello + ListThreads.
pub(crate) fn connected() -> Result<()> {
    if TRIAL.swap(false, Ordering::AcqRel) {
        acknowledge()?;
        let mut permission = [0];
        std::io::stdin().read_exact(&mut permission)?;
        ensure!(permission == [1], "Dev trial was not committed");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(root: &Path) -> Result<Trial> {
        fs::create_dir(root.join("identity"))?;
        fs::create_dir(root.join("profile"))?;
        fs::write(
            root.join("identity/device-key.bin"),
            "not a real credential",
        )?;
        fs::write(root.join("profile/saved.json"), "preferences")?;
        fs::write(root.join(CLIENT), b"old-client")?;
        fs::write(root.join(NEXT), b"new-client")?;
        Ok(Trial {
            previous: digest(&root.join(CLIENT))?,
            target: Current {
                commit: "1".repeat(40),
                size: 10,
                sha256: digest(&root.join(NEXT))?,
                promotion: 3,
                rollback: false,
            },
        })
    }

    #[test]
    fn dev_update_waits_for_other_processes_and_reclaims_only_stale_markers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let path = root.join("dev-window-0");
        let file = File::create(&path)?;
        file.try_lock()?;
        assert!(check_windows(root, false).is_err());
        let _guard = lock(root)?;
        assert!(check_windows(root, true).is_err());
        drop(file);
        check_windows(root, false)?;
        assert!(path.exists());
        check_windows(root, true)?;
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn dev_update_requires_explicit_consent_and_one_switch() -> Result<()> {
        assert!(!consent(&b""[..])?);
        assert!(consent(&b"1"[..])?);
        assert!(consent(&b"0"[..]).is_err());
        assert!(consent(&b"11"[..]).is_err());
        let root = tempfile::tempdir()?;
        let _guard = lock(root.path())?;
        assert!(lock(root.path()).is_err());
        Ok(())
    }

    #[test]
    fn dev_update_rejects_truncated_extended_corrupt_or_substituted_download() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let trial = fixture(root)?;
        for bytes in ["new", "new-client!", "NEW-client"] {
            assert!(smol::block_on(download(bytes.as_bytes(), &trial.target, root)).is_err());
        }
        let verified = smol::block_on(download(&b"new-client"[..], &trial.target, root))?;
        drop(verified.persist(root.join(NEXT))?);
        fs::write(root.join(NEXT), "NEW-client")?;
        assert!(trial
            .switch(root, || panic!("started corrupt file"))
            .is_err());
        assert_eq!(digest(&root.join(CLIENT))?, trial.previous);
        let mut invalid = trial.target.clone();
        invalid.size = dev::MAX_BYTES + 1;
        assert!(invalid.validate().is_err());
        invalid.size = 10;
        invalid.commit.truncate(9);
        assert!(invalid.validate().is_err());
        Ok(())
    }

    #[test]
    fn dev_update_switch_restores_after_launch_and_reconnect_failure() -> Result<()> {
        for failure in [Some("failed to launch"), Some("connection timed out"), None] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let trial = fixture(root)?;
            let result = trial.switch(root, || {
                assert_eq!(fs::read(root.join(CLIENT))?, b"new-client");
                if let Some(reason) = failure {
                    bail!(reason);
                }
                Ok(())
            });
            assert_eq!(failure.is_some(), result.is_err());
            if failure.is_some() {
                assert_eq!(digest(&root.join(CLIENT))?, trial.previous);
            } else {
                trial.target.verify(&root.join(CLIENT))?;
                assert_eq!(digest(&root.join(PREVIOUS))?, trial.previous);
            }
            assert_eq!(
                fs::read(root.join("identity/device-key.bin"))?,
                b"not a real credential"
            );
            assert_eq!(fs::read(root.join("profile/saved.json"))?, b"preferences");
        }
        Ok(())
    }

    #[test]
    fn dev_update_child_must_connect_and_pass_final_freshness_check() -> Result<()> {
        for case in ["exit", "timeout", "stale", "connected"] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let trial = fixture(root)?;
            fs::write(root.join(JOURNAL), "unfinished")?;
            #[cfg(windows)]
            let mut command = {
                let mut cmd = Command::new("powershell.exe");
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
                cmd.args(["-NoProfile", "-NonInteractive", "-Command", match case {
                    "exit" => "exit 1",
                    "timeout" => "[Threading.Thread]::Sleep(30000)",
                    _ => "[Console]::OpenStandardOutput().WriteByte(1); if ([Console]::OpenStandardInput().ReadByte() -ne 1) { exit 2 }",
                }]);
                cmd
            };
            #[cfg(not(windows))]
            let mut command = {
                let mut cmd = Command::new("sh");
                cmd.args([
                    "-c",
                    match case {
                        "exit" => "exit 1",
                        "timeout" => "exec sleep 30",
                        _ => r#"printf '\001'; test "$(od -An -tu1 | tr -d ' ')" = 1"#,
                    },
                ]);
                cmd
            };
            let timeout = if case == "timeout" {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(10)
            };
            let result = trial.switch(root, || {
                let mut child = command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()?;
                supervise_trial(root, &mut child, timeout, || {
                    ensure!(case != "stale", "host changed");
                    Ok(())
                })?;
                ensure!(child.wait()?.success(), "trial didn't receive consent");
                Ok(())
            });
            if case == "connected" {
                result?;
                trial.target.verify(&root.join(CLIENT))?;
                assert!(!root.join(JOURNAL).exists());
            } else {
                assert!(result.is_err(), "{case}");
                assert_eq!(digest(&root.join(CLIENT))?, trial.previous);
                assert!(root.join(JOURNAL).is_file());
            }
        }
        Ok(())
    }

    #[test]
    fn dev_update_interrupted_trial_verifies_backup_before_recovery() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let trial = fixture(root)?;
        fs::write(root.join(JOURNAL), "unfinished")?;
        trial.switch(root, || Ok(()))?;
        fs::write(root.join(PREVIOUS), "tampered")?;
        assert!(trial.restore(root).is_err());
        trial.target.verify(&root.join(CLIENT))?;
        fs::write(root.join(PREVIOUS), "old-client")?;
        trial.restore(root)?;
        assert_eq!(digest(&root.join(CLIENT))?, trial.previous);
        assert!(!root.join(JOURNAL).exists());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn dev_update_dpapi_journal_is_bound_to_device() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let trial = fixture(root)?;
        let mut settings = Settings {
            delivery: [3; 16],
            generation: 1,
            endpoint: "100.65.3.1:49964".parse()?,
            server_node: "fixture-HNO3".into(),
            client_node: "fixture-ZnO".into(),
            tls_pin: [42; 32],
            client_public: [17; 32],
            receiver: None,
        };
        let file = root
            .join("identity")
            .join(fuzukue_server_protocol::enrollment::REMOTE_SETTINGS);
        fs::write(&file, serde_json::to_vec(&settings)?)?;
        trial.save(root)?;
        assert_eq!(Trial::read(root)?.target, trial.target);
        settings.delivery[0] ^= 1;
        fs::write(file, serde_json::to_vec(&settings)?)?;
        assert!(Trial::read(root).is_err());
        Ok(())
    }
}
