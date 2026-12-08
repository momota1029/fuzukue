//! Run the installed Linux worker with a Windows-owned control pipe.

use super::store::{check_directory, check_file};
use crate::update_channel::{read_bytes, HandoffInstallation};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    os::unix::{net::UnixStream, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize)]
struct Ready<'a> {
    run: &'a str,
    socket: &'a str,
    // Only the path is reported. The key remains in the private directory.
    owner_key: &'a Path,
}

/// Start a verified local worker and drain it when the control pipe closes.
pub(crate) fn run(
    root: &Path,
    id: &str,
    run: &str,
    host: &str,
    expected: &str,
    expected_journal: &str,
) -> Result<()> {
    ensure!(
        super::identifier(id) && super::identifier(run),
        "invalid Linux worker identity"
    );
    ensure!(
        !host.is_empty() && !host.chars().any(char::is_control),
        "invalid Linux worker host"
    );
    let installation = HandoffInstallation::lock(root)?;
    let identity = root.join("handoff-install-id");
    check_file(&identity)?;
    ensure!(
        read_bytes(&identity)? == id.as_bytes(),
        "WSL installation identity mismatch"
    );
    let revision = installation.worker_revision()?;
    let actual = installation
        .journal_store()?
        .read()?
        .map(|journal| (journal.plan.handoff, journal.phase));
    let expected_decision: Option<(fuzukue_server_protocol::updater::Handoff, super::Phase)> =
        serde_json::from_str(expected_journal)?;
    ensure!(
        actual == expected_decision,
        "WSL journal disagrees with the Windows boot decision"
    );
    ensure!(
        revision == expected,
        "WSL worker does not select the expected signed release"
    );
    let program = root
        .join("versions")
        .join(revision)
        .join("toryo/toryo-server");
    let work = tempfile::Builder::new()
        .prefix("native-worker-")
        .tempdir_in(root)?;
    let legacy = root.parent().map(|parent| parent.join("toryo"));
    let management = match legacy {
        Some(path)
            if root
                .file_name()
                .is_some_and(|name| name == "update-install")
                && path.exists() =>
        {
            super::store::check_installation_root(&path)?;
            path
        }
        _ => root.join("native-worker"),
    };
    if !management.exists() {
        fs::create_dir(&management)?;
    }
    check_directory(&management)?;
    let drain = work.path().join("drain");
    let endpoint = work.path().join("endpoint");
    let owner_key = work.path().join("owner-key");
    let mut child = Command::new(program);
    child
        .arg(&management)
        .arg(host)
        .args(["--agent-owner", "--owner-key-file"])
        .arg(&owner_key)
        .env_remove("FUZUKUE_UPDATE_INSTALL")
        .env("FUZUKUE_IDLE_SHUTDOWN_FILE", &drain)
        .stdin(Stdio::null())
        .stdout(File::create_new(&endpoint)?)
        .stderr(Stdio::inherit())
        .process_group(0);
    // SAFETY: The pre-exec closure uses only process syscalls, and the child
    // checks the parent again after arming the signal.
    unsafe {
        let parent = libc::getpid();
        child.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let mut worker = Worker(child.spawn().context("start installed WSL worker")?);
    let (close, closed) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut command = [0];
        while matches!(input.read(&mut command), Ok(1)) {
            if close.send(command[0] == b'F').is_err() || command[0] == b'F' {
                return;
            }
        }
        let _ = close.send(false);
    });

    let until = Instant::now() + Duration::from_secs(30);
    let socket = loop {
        ensure!(Instant::now() < until, "WSL worker readiness timed out");
        ensure!(
            worker.0.try_wait()?.is_none(),
            "WSL worker exited before readiness"
        );
        let mut socket = String::new();
        BufReader::new(File::open(&endpoint)?.take(4096)).read_line(&mut socket)?;
        if let Some(socket) = socket.strip_suffix('\n') {
            ensure!(
                Path::new(socket).is_absolute(),
                "WSL worker endpoint must be absolute"
            );
            if owner_key.is_file() && UnixStream::connect(socket).is_ok() {
                break socket.to_owned();
            }
        }
        if closed.try_recv().is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    };
    super::participant::send(
        &mut io::stdout().lock(),
        &Ready {
            run,
            socket: &socket,
            owner_key: &owner_key,
        },
    )?;

    let mut draining = false;
    loop {
        if let Some(exit) = worker.0.try_wait()? {
            ensure!(exit.success(), "WSL worker exited with {exit}");
            return Ok(());
        }
        match closed.recv_timeout(Duration::from_millis(100)) {
            Ok(true) => return Ok(()),
            Ok(false) if !draining => {
                File::create_new(&drain)?.sync_all()?;
                draining = true;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                thread::sleep(Duration::from_millis(100));
            }
            _ => {}
        }
    }
}

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        // SAFETY: The child created this process group and its handle is
        // retained here. A terminated worker may still have descendants.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}
