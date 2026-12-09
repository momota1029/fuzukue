use crate::{
    update_channel::handoff::{Cohort, Plan},
    windows::Job,
};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::signed_update::Role;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    net::SocketAddr,
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub(super) const STARTUP_TIMEOUT: Duration = Duration::from_secs(120);

/// An isolated boot trial. The ordinary launcher owns application sessions
/// outside the transaction. These processes run while the updater owns the lease.
pub(super) struct Trial {
    job: Option<Job>,
    processes: [Child; 3],
    _directory: tempfile::TempDir,
}

impl Drop for Trial {
    fn drop(&mut self) {
        self.job.take();
        for child in &mut self.processes {
            let _ = child.wait();
        }
    }
}

impl Trial {
    pub(super) fn start(
        root: &Path,
        plan: &Plan,
        cohort: &Cohort,
        deadline: Instant,
    ) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix(&format!("handoff-{}-", plan.handoff.restart_nonce))
            .tempdir_in(root)?;
        let path = directory.path();
        let job = Job::create()?;
        let worker_home = path.join("worker");
        let worker_log = path.join("worker.log");
        let mut worker = command(root, cohort, Role::Toryo, "toryo-server.exe", path);
        worker
            .arg(&worker_home)
            .args(["fuzukue-handoff", "--agent-owner", "--owner-key-file"])
            .arg(path.join("worker-key"));
        let mut worker = spawn(&job, worker, &worker_log)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        wait(&mut worker, "Windows worker", &worker_log, deadline, || {
            let Ok(pipe) = crate::local::discover_pipe(&worker_home) else {
                return Ok(None);
            };
            let connected = runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(150),
                    crate::local::connect_pipe(&pipe),
                )
                .await
                .is_ok_and(|result| result.is_ok())
            });
            Ok(connected.then_some(()))
        })?;

        let server_home = path.join("server");
        fs::create_dir(&server_home)?;
        fs::write(
            server_home.join("config.toml"),
            "port = 0\n\
             listen_address = '127.0.0.1'\n\
             [models]\n\
             front = 'sonnet'\n\
             [[toryo]]\n\
             host = 'fuzukue-handoff'\n\
             management_directory = '../worker'\n\
             owner_key_file = '../worker-key'\n\
             project_model = 'sonnet'\n",
        )?;
        let server_log = path.join("server.log");
        let mut server = command(root, cohort, Role::Server, "fuzukue-server.exe", path);
        server.args(["serve", "--home"]).arg(&server_home);
        let mut server = spawn(&job, server, &server_log)?;
        let address = wait(&mut server, "Windows server", &server_log, deadline, || {
            let log = bounded_text(&server_log, 64 * 1024)?.unwrap_or_default();
            let Some(value) = log
                .lines()
                .find_map(|line| line.strip_prefix("fuzukue-server listening on "))
            else {
                return Ok(None);
            };
            let address: SocketAddr = value
                .parse()
                .context("invalid server trial listener address")?;
            ensure!(
                address.ip().is_loopback() && address.port() != 0,
                "invalid Windows trial listener"
            );
            Ok(Some(address))
        })?;

        let ready_path = path.join("client-ready");
        let mut client = command(root, cohort, Role::Client, "fuzukue-client.exe", path);
        client
            .arg(address.to_string())
            .env("FUZUKUE_CLIENT_STATE_DIR", path.join("client"))
            .env("FUZUKUE_MANAGED_CLIENT", "1")
            .env("FUZUKUE_CLIENT_UPDATE_READY", &ready_path);
        let client_log = path.join("client.log");
        let mut client = spawn(&job, client, &client_log)?;
        wait(&mut client, "Windows client", &client_log, deadline, || {
            let Some(actual) = bounded_text(&ready_path, 256)? else {
                return Ok(None);
            };
            ensure!(
                actual == cohort[&Role::Client].revision,
                "client reported a different revision"
            );
            Ok(Some(()))
        })?;
        ensure!(
            server.try_wait()?.is_none() && worker.try_wait()?.is_none(),
            "a trial worker or server exited during client startup"
        );

        Ok(Self {
            job: Some(job),
            processes: [worker, server, client],
            _directory: directory,
        })
    }
}

fn command(root: &Path, cohort: &Cohort, role: Role, file: &str, work: &Path) -> Command {
    let exe = root
        .join("versions")
        .join(&cohort[&role].revision)
        .join(role.name())
        .join(file);
    let mut command = Command::new(exe);
    command
        .current_dir(work)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null());
    // The provisional session owns an isolated profile and inherits no
    // supervisor requests or release feeds. The updater holds the lease.
    for variable in [
        "FUZUKUE_UPDATE_INSTALL",
        "FUZUKUE_UPDATE_FEED",
        "FUZUKUE_UPDATE_CHANNEL",
        "FUZUKUE_DOGFOOD_OPERATOR_ROOT",
        "FUZUKUE_DOGFOOD_OPERATOR_ADDRESS",
        "FUZUKUE_DOGFOOD_TAILSCALE_LISTEN",
        "FUZUKUE_ENVIRONMENT_ROUTES",
        "FUZUKUE_IDLE_SHUTDOWN_FILE",
        "FUZUKUE_CLIENT_UPDATE_READY",
    ] {
        command.env_remove(variable);
    }
    command
}

fn spawn(job: &Job, mut command: Command, log: &Path) -> Result<Child> {
    let file = File::create_new(log)?;
    let mut child = command
        .stdout(file.try_clone()?)
        .stderr(file)
        .spawn()
        .with_context(|| {
            format!(
                "start signed trial program {}",
                command.get_program().to_string_lossy()
            )
        })?;
    if let Err(error) = job.attach(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error).context("contain Windows trial process");
    }
    Ok(child)
}

fn bounded_text(path: &Path, limit: u64) -> Result<Option<String>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= limit,
        "trial startup output exceeds its size limit"
    );
    Ok(Some(text))
}

fn wait<T>(
    child: &mut Child,
    name: &str,
    log: &Path,
    deadline: Instant,
    mut probe: impl FnMut() -> Result<Option<T>>,
) -> Result<T> {
    loop {
        let diagnostic = || {
            bounded_text(log, 64 * 1024)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        ensure!(
            Instant::now() < deadline,
            "{name} did not become ready\n{}",
            diagnostic()
        );
        if let Some(exit) = child.try_wait()? {
            anyhow::bail!("{name} exited during startup with {exit}\n{}", diagnostic());
        }
        if let Some(ready) = probe()? {
            return Ok(ready);
        }
        thread::sleep(Duration::from_millis(50));
    }
}
