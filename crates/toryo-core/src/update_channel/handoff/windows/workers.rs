//! Windows and WSL Toryo instances owned by the native server.

use super::{
    runtime::{new_id, worker_actor},
    NativeRuntime,
};
use crate::windows::Job;
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::signed_update::Role;
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{BufReader, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WslReady {
    run: String,
    socket: String,
    owner_key: String,
}

/// Own the local Toryo jobs and the control pipe to the WSL worker.
pub struct NativeWorkers {
    windows: Child,
    wsl: Child,
    control: Option<ChildStdin>,
    job: Job,
    directory: tempfile::TempDir,
    pub management: PathBuf,
    pub windows_owner_key: PathBuf,
    pub wsl_owner_key: PathBuf,
    pub wsl_socket: String,
    pub wsl_bridge: String,
    pub wsl_user: String,
}

impl NativeWorkers {
    pub fn start(runtime: &NativeRuntime, windows_host: &str, wsl_host: &str) -> Result<Self> {
        let job = Job::create()?;
        let directory = tempfile::Builder::new()
            .prefix("native-workers-")
            .tempdir_in(runtime.root())?;
        let root = directory.path();
        let management = runtime.windows_management();
        if !management.exists() {
            fs::create_dir(&management)?;
        }
        super::super::store::check_directory(&management)?;
        let windows_owner_key = root.join("owner-key");
        let mut windows = Command::new(runtime.executable(Role::Toryo, "toryo-server.exe"))
            .arg(&management)
            .arg(worker_actor(runtime.root(), windows_host))
            .args(["--agent-owner", "--owner-key-file"])
            .arg(&windows_owner_key)
            .stdin(Stdio::null())
            .stdout(File::create_new(root.join("windows-endpoint"))?)
            .stderr(File::create_new(root.join("windows.log"))?)
            .env_remove("FUZUKUE_UPDATE_INSTALL")
            .env("FUZUKUE_IDLE_SHUTDOWN_FILE", root.join("drain"))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .context("start Windows Toryo")?;
        if let Err(error) = job.attach(&windows) {
            let _ = windows.kill();
            let _ = windows.wait();
            return Err(error).context("contain Windows Toryo");
        }

        let run = new_id()?;
        let wsl_actor = worker_actor(runtime.root(), wsl_host);
        let (mut command, wsl_bridge, wsl_user) = runtime.wsl_worker(&run, wsl_actor)?;
        let mut wsl = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(File::create_new(root.join("wsl.log"))?)
            .spawn()
            .context("start WSL Toryo")?;
        let control = wsl.stdin.take();
        let output = wsl.stdout.take().context("missing WSL readiness pipe")?;
        let (send, ready) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let result =
                super::super::participant::receive::<WslReady>(&mut BufReader::new(output));
            let _ = send.send(result);
        });

        let mut workers = Self {
            windows,
            wsl,
            control,
            job,
            directory,
            management,
            windows_owner_key,
            wsl_owner_key: PathBuf::new(),
            wsl_socket: String::new(),
            wsl_bridge,
            wsl_user,
        };
        let reply = ready
            .recv_timeout(Duration::from_secs(35))
            .context("waiting for WSL Toryo readiness")??
            .context("WSL Toryo did not publish readiness")?;
        let enrollment = runtime.wsl_identity();
        ensure!(
            reply.run == run
                && reply.socket.starts_with('/')
                && !reply.socket.chars().any(char::is_control)
                && reply
                    .owner_key
                    .starts_with(&format!("{}/native-worker-", enrollment.root))
                && reply.owner_key.ends_with("/owner-key")
                && reply.owner_key[1..]
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | "..") && !part.contains('\\')),
            "WSL worker returned readiness for a different runtime"
        );
        let mut owner = PathBuf::from(format!(r"\\wsl.localhost\{}", enrollment.distribution));
        owner.extend(reply.owner_key[1..].split('/'));
        workers.wsl_owner_key = owner;
        workers.wsl_socket = reply.socket;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !workers.windows_owner_key.is_file()
            || crate::local::discover_pipe(&workers.management).is_err()
        {
            workers.check_running()?;
            ensure!(
                Instant::now() < deadline,
                "Windows Toryo did not publish its endpoint"
            );
            thread::sleep(Duration::from_millis(50));
        }
        Ok(workers)
    }

    pub fn check_running(&mut self) -> Result<()> {
        ensure!(self.windows.try_wait()?.is_none(), "Windows Toryo exited");
        ensure!(self.wsl.try_wait()?.is_none(), "WSL Toryo exited");
        Ok(())
    }

    pub fn drain(&mut self, timeout: Duration) -> Result<()> {
        File::create_new(self.directory.path().join("drain"))?.sync_all()?;
        if let Some(control) = &mut self.control {
            control.write_all(b"D")?;
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let (Some(windows), Some(wsl)) = (self.windows.try_wait()?, self.wsl.try_wait()?) {
                ensure!(
                    windows.success() && wsl.success(),
                    "Toryo failed during drain"
                );
                ensure!(
                    self.job.active()? == 0,
                    "Windows Toryo still has running descendants"
                );
                self.control.take();
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "Toryo is still draining");
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for NativeWorkers {
    fn drop(&mut self) {
        if let Some(mut control) = self.control.take() {
            let _ = control.write_all(b"F");
        }
        let _ = self.job.stop();
        let _ = self.windows.wait();
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.wsl.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
        if matches!(self.wsl.try_wait(), Ok(None)) {
            let _ = self.wsl.kill();
        }
        let _ = self.wsl.wait();
    }
}
