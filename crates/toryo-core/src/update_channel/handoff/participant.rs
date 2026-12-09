//! Pipe protocol for the Linux participant of a Windows handoff.

use super::{Journal, Plan};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{signed_update::MAX_METADATA, updater::Handoff};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{BufRead, Read, Write};

pub(super) fn receive<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    let mut frame = Vec::new();
    input
        .take(MAX_PARTICIPANT_FRAME + 1)
        .read_until(b'\n', &mut frame)?;
    if frame.is_empty() {
        return Ok(None);
    }
    ensure!(
        frame.len() as u64 <= MAX_PARTICIPANT_FRAME && frame.ends_with(b"\n"),
        "invalid WSL handoff frame"
    );
    serde_json::from_slice(&frame)
        .map(Some)
        .context("decode WSL handoff frame")
}

pub(super) fn send(output: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let frame = serde_json::to_vec(value)?;
    ensure!(
        (frame.len() as u64) < MAX_PARTICIPANT_FRAME,
        "WSL handoff frame exceeds the size limit"
    );
    output.write_all(&frame)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

pub const MAX_PARTICIPANT_FRAME: u64 = MAX_METADATA * 2 + 4096;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub plan: Plan,
    pub signed_channel: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    ReadJournal,
    WriteJournal { journal: Box<Journal> },
    CheckCohort { target: bool },
    Switch { target: bool },
    StartTrial { target: bool },
    CheckTrial,
    StopTrial,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Accepted,
    Journal { journal: Option<Box<Journal>> },
    Ready { handoff: Handoff },
    TrialFailed { message: String },
}

#[cfg(target_os = "linux")]
pub(super) mod linux {
    use super::*;
    use crate::update_channel::{
        handoff::{identifier, store::check_file, Host, Phase},
        read_bytes, HandoffInstallation,
    };
    use fuzukue_server_protocol::signed_update::Role;
    use std::{
        fs::File,
        io::{self, BufReader},
        os::unix::{net::UnixStream, process::CommandExt},
        path::Path,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    pub(in crate::update_channel) fn serve(root: &Path) -> Result<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let distro =
            std::env::var("WSL_DISTRO_NAME").context("handoff participant requires WSL")?;
        session(root, &distro, stdin.lock(), stdout.lock())
    }

    pub(crate) fn session(
        root: &Path,
        distro: &str,
        mut input: impl BufRead,
        mut output: impl Write,
    ) -> Result<()> {
        let installation = HandoffInstallation::lock(root)?;
        let hello: Hello = receive(&mut input)?.context("missing participant hello")?;
        hello.plan.validate()?;
        let identity = root.join("handoff-install-id");
        check_file(&identity)?;
        let install_id = String::from_utf8(read_bytes(&identity)?)?;
        ensure!(
            identifier(&install_id) && install_id == hello.plan.install_id,
            "handoff installation identity mismatch"
        );
        // SAFETY: geteuid reads the calling process's effective user ID.
        let uid = unsafe { libc::geteuid() };
        let wsl = &hello.plan.wsl_identity;
        ensure!(
            distro == wsl.distribution && uid == wsl.uid && root == Path::new(&wsl.root),
            "handoff WSL identity mismatch"
        );
        let store = installation.journal_store()?;
        let prepared = Journal {
            plan: hello.plan.clone(),
            phase: Phase::Prepared,
            ready: None,
        };
        let envelope = hello.signed_channel.as_deref().map(str::as_bytes);
        send(&mut output, &Reply::Accepted)?;
        let mut trial = None;
        while let Some(request) = receive(&mut input)? {
            let current = match store.read()? {
                Some(record) if record.plan != hello.plan => {
                    ensure!(
                        record.phase.is_terminal(),
                        "WSL journal belongs to another incomplete handoff"
                    );
                    installation.check_cohort(
                        &record.plan.wsl,
                        record.phase == Phase::Committed,
                    )?;
                    None
                }
                record => record,
            };
            let reply = match request {
                Request::ReadJournal => {
                    installation.check(
                        current.as_ref().unwrap_or(&prepared),
                        Host::Wsl,
                        envelope,
                    )?;
                    Reply::Journal {
                        journal: current.map(Box::new),
                    }
                }
                Request::WriteJournal { journal } => {
                    ensure!(
                        journal.plan == hello.plan,
                        "journal update belongs to another handoff"
                    );
                    check_transition(current.as_ref(), &journal)?;
                    installation.check(&journal, Host::Wsl, envelope)?;
                    store.write(&journal)?;
                    Reply::Accepted
                }
                Request::CheckCohort { target } => {
                    ensure!(!target || current.is_some(), "WSL has no handoff journal");
                    installation.check(
                        current.as_ref().unwrap_or(&prepared),
                        Host::Wsl,
                        envelope,
                    )?;
                    installation.check_cohort(&hello.plan.wsl, target)?;
                    Reply::Accepted
                }
                Request::Switch { target } => {
                    ensure!(trial.is_none(), "stop the WSL trial before switching");
                    let record = current.context("WSL has no handoff journal")?;
                    installation.switch(&record, Host::Wsl, envelope, target)?;
                    Reply::Accepted
                }
                Request::StartTrial { target } => {
                    let record = current.context("WSL has no handoff journal")?;
                    let phase = if target {
                        Phase::Switching
                    } else {
                        Phase::RollbackIntent
                    };
                    ensure!(
                        record.phase == phase && trial.is_none(),
                        "WSL has no matching trial intent"
                    );
                    installation.check_cohort(&hello.plan.wsl, target)?;
                    match Trial::start(root, &hello.plan, target) {
                        Ok(started) => {
                            trial = Some(started);
                            Reply::Ready {
                                handoff: hello.plan.handoff.clone(),
                            }
                        }
                        Err(error) => Reply::TrialFailed {
                            message: error.to_string(),
                        },
                    }
                }
                Request::CheckTrial => {
                    let trial: &mut Trial = trial.as_mut().context("WSL has no live trial")?;
                    if trial.process.try_wait()?.is_none() {
                        Reply::Ready {
                            handoff: hello.plan.handoff.clone(),
                        }
                    } else {
                        Reply::TrialFailed {
                            message: "WSL worker exited during the trial".into(),
                        }
                    }
                }
                Request::StopTrial => {
                    trial.take();
                    Reply::Accepted
                }
            };
            send(&mut output, &reply)?;
        }
        Ok(())
    }

    fn check_transition(current: Option<&Journal>, next: &Journal) -> Result<()> {
        use Phase::*;

        if current == Some(next) {
            return Ok(());
        }
        let legal = match (current.map(|record| record.phase), next.phase) {
            (None, Prepared | Aborted)
            | (Some(Prepared), Switching | RollbackIntent | Aborted)
            | (Some(Switching), CommitIntent | RollbackIntent)
            | (Some(RollbackIntent), RolledBack) => true,
            (Some(CommitIntent), Committed) => {
                current.is_some_and(|record| record.ready == next.ready)
            }
            _ => false,
        };
        ensure!(legal, "invalid WSL journal transition");
        Ok(())
    }

    struct Trial {
        process: Child,
        _directory: tempfile::TempDir,
    }

    impl Trial {
        fn start(root: &Path, plan: &Plan, target: bool) -> Result<Self> {
            let cohort = if target {
                &plan.wsl.target
            } else {
                &plan.wsl.before
            };
            let directory = tempfile::Builder::new()
                .prefix(&format!("handoff-{}-", plan.handoff.restart_nonce))
                .tempdir_in(root)?;
            let program = root
                .join("versions")
                .join(&cohort[&Role::Toryo].revision)
                .join("toryo")
                .join("toryo-server");
            let output = directory.path().join("endpoint");
            let mut command = Command::new(program);
            command
                .arg(directory.path().join("worker"))
                .arg("fuzukue-handoff")
                .env_remove("FUZUKUE_UPDATE_INSTALL")
                .env_remove("FUZUKUE_IDLE_SHUTDOWN_FILE")
                .stdin(Stdio::null())
                .stdout(File::create_new(&output)?)
                .stderr(File::create_new(directory.path().join("worker.log"))?);
            // SAFETY: Only async-signal-safe syscalls run before exec. Recheck
            // the parent after installing the signal to cover a concurrent exit.
            unsafe {
                let parent = libc::getpid();
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
            let process = command.spawn().context("start signed WSL worker")?;
            let mut trial = Self {
                process,
                _directory: directory,
            };
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if let Some(exit) = trial.process.try_wait()? {
                    anyhow::bail!("WSL trial worker exited during startup with {exit}");
                }
                let mut line = String::new();
                BufReader::new(File::open(&output)?.take(4096)).read_line(&mut line)?;
                if let Some(socket) = line.strip_suffix('\n') {
                    ensure!(
                        Path::new(socket).is_absolute(),
                        "invalid WSL worker endpoint"
                    );
                    if UnixStream::connect(socket).is_ok() {
                        return Ok(trial);
                    }
                }
                ensure!(
                    Instant::now() < deadline,
                    "WSL trial worker did not become ready"
                );
                thread::sleep(Duration::from_millis(50));
            }
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}
