use super::{Journal, Operation, Plan, WslIdentity};
use crate::update_channel::{
    handoff::participant::{receive, send, Hello, Reply, Request},
    HandoffInstallation,
};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::{signed_update::Role, updater::Handoff};
use std::{
    cell::Cell,
    ffi::OsString,
    io::BufReader,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
};

const RPC_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct Participant {
    child: Child,
    input: Option<mpsc::Sender<Frame>>,
    output: mpsc::Receiver<Result<Reply>>,
    closed: Cell<bool>,
}

enum Frame {
    Hello(Box<Hello>),
    Request(Request),
}

impl Participant {
    pub(super) fn start(
        installation: &HandoffInstallation,
        plan: &Plan,
        envelope: Option<&str>,
    ) -> Result<Self> {
        let wsl = &plan.wsl_identity;
        let cohort = if plan.operation == Operation::Apply {
            &plan.wsl.target
        } else {
            &plan.wsl.before
        };
        let version = &cohort[&Role::Toryo];
        ensure!(
            [&plan.windows.before, &plan.windows.target]
                .iter()
                .any(|windows| windows.values().any(|slot| slot == version)),
            "no verified Windows manifest anchors the WSL participant"
        );
        let path = format!("{}/versions/{}/toryo/toryo", wsl.root, version.revision);
        let expected = installation.wsl_participant_digest(version)?;
        let deadline = Instant::now() + RPC_TIMEOUT;
        let prefix = system_wsl(wsl)?;
        verify_program(&prefix, &path, &expected, wsl.uid, deadline)?;

        let mut child = prefix
            .command()
            .args([&path, "update", "handoff-participant", &wsl.root])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("start signed WSL participant")?;
        let mut stdin = child
            .stdin
            .take()
            .context("missing participant input pipe")?;
        let mut stdout = BufReader::new(
            child
                .stdout
                .take()
                .context("missing participant output pipe")?,
        );
        let (input, requests) = mpsc::channel();
        let (replies, output) = mpsc::sync_channel(1);
        thread::spawn(move || {
            for frame in requests {
                let result = match frame {
                    Frame::Hello(hello) => send(&mut stdin, &hello),
                    Frame::Request(request) => send(&mut stdin, &request),
                }
                .and_then(|()| {
                    receive(&mut stdout)?.context("WSL participant closed its reply pipe")
                });
                let failed = result.is_err();
                if replies.send(result).is_err() || failed {
                    break;
                }
            }
        });
        let peer = Self {
            child,
            input: Some(input),
            output,
            closed: Cell::new(false),
        };
        accepted(peer.exchange(
            Frame::Hello(Box::new(Hello {
                plan: plan.clone(),
                signed_channel: envelope.map(str::to_owned),
            })),
            Instant::now() + RPC_TIMEOUT,
        )?)?;
        Ok(peer)
    }

    fn exchange(&self, frame: Frame, deadline: Instant) -> Result<Reply> {
        ensure!(!self.closed.get(), "WSL participant stopped responding");
        self.input
            .as_ref()
            .context("closed WSL participant")?
            .send(frame)
            .map_err(|_| anyhow::anyhow!("WSL participant stopped accepting requests"))?;
        let reply = self
            .output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .context("waiting for WSL handoff reply")
            .and_then(|reply| reply);
        self.closed.set(reply.is_err());
        reply
    }

    fn request(&self, request: Request) -> Result<Reply> {
        self.exchange(Frame::Request(request), Instant::now() + RPC_TIMEOUT)
    }

    pub(super) fn journal(&self) -> Result<Option<Journal>> {
        match self.request(Request::ReadJournal)? {
            Reply::Journal { journal } => Ok(journal.map(|record| *record)),
            _ => bail!("unexpected WSL journal reply"),
        }
    }

    pub(super) fn write_journal(&self, journal: &Journal) -> Result<()> {
        accepted(self.request(Request::WriteJournal {
            journal: Box::new(journal.clone()),
        })?)
    }

    pub(super) fn check_cohort(&self, target: bool) -> Result<()> {
        accepted(self.request(Request::CheckCohort { target })?)
    }

    pub(super) fn switch(&self, target: bool) -> Result<()> {
        accepted(self.request(Request::Switch { target })?)
    }

    pub(super) fn stop_trial(&self) -> Result<()> {
        accepted(self.request(Request::StopTrial)?)
    }

    pub(super) fn start_trial(
        &self,
        handoff: &Handoff,
        target: bool,
        deadline: Instant,
    ) -> Result<()> {
        self.ready(handoff, Request::StartTrial { target }, deadline)
    }

    pub(super) fn check_trial(&self, handoff: &Handoff, deadline: Instant) -> Result<()> {
        self.ready(handoff, Request::CheckTrial, deadline)
    }

    fn ready(&self, handoff: &Handoff, request: Request, deadline: Instant) -> Result<()> {
        match self.exchange(Frame::Request(request), deadline)? {
            Reply::Ready { handoff: ready } if &ready == handoff => Ok(()),
            Reply::TrialFailed { message } => bail!("WSL worker readiness failed: {message}"),
            _ => bail!("WSL worker did not return readiness for this handoff"),
        }
    }
}

impl Drop for Participant {
    fn drop(&mut self) {
        // Closing the request pipe lets the participant release its lease and
        // stop its trial before the wsl.exe proxy is reaped.
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(3);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

fn accepted(reply: Reply) -> Result<()> {
    ensure!(
        matches!(reply, Reply::Accepted),
        "unexpected WSL participant reply"
    );
    Ok(())
}

pub(super) struct WslCommand<'a> {
    executable: PathBuf,
    distribution: &'a str,
}

impl WslCommand<'_> {
    pub(super) fn output(&self, args: &[&str], deadline: Instant) -> Result<String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let mut command = tokio::process::Command::from(self.command());
        command.args(args).kill_on_drop(true);
        let output = runtime.block_on(async {
            tokio::time::timeout(
                deadline.saturating_duration_since(Instant::now()),
                command.output(),
            ).await
        }).context("waiting for WSL command")??;
        ensure!(
            output.status.success(),
            "WSL command failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    pub(super) fn linux_path(&self, path: &std::path::Path, deadline: Instant) -> Result<String> {
        let path = path.to_str().context("shared Windows path must be Unicode")?;
        let output = self.output(&["/usr/bin/wslpath", "-a", "-u", path], deadline)?;
        Ok(output.trim_end_matches(['\r', '\n']).to_owned())
    }

    pub(super) fn feed_path(&self, feed: &std::path::Path, deadline: Instant) -> Result<String> {
        let source = feed.to_str().context("update feed must be Unicode")?;
        if source.starts_with("https://") || source.starts_with("http://") || source.starts_with("github:") {
            Ok(source.to_owned())
        } else {
            self.linux_path(feed, deadline)
        }
    }

    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(&self.executable);
        command
            .args(["--distribution", self.distribution, "--exec"])
            .creation_flags(CREATE_NO_WINDOW);
        command
    }
}

pub(super) fn system_wsl(identity: &WslIdentity) -> Result<WslCommand<'_>> {
    let mut path = [0; 32768];
    // SAFETY: path is a writable UTF-16 buffer.
    let length = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    ensure!(
        length > 0 && length < path.len(),
        "cannot locate the Windows system directory"
    );
    Ok(WslCommand {
        executable: PathBuf::from(OsString::from_wide(&path[..length])).join("wsl.exe"),
        distribution: &identity.distribution,
    })
}

pub(super) fn verify_program(
    wsl: &WslCommand<'_>,
    program: &str,
    digest: &str,
    uid: u32,
    deadline: Instant,
) -> Result<()> {
    ensure!(
        wsl.output(&["/usr/bin/id", "-u"], deadline)?.trim().parse::<u32>()? == uid,
        "WSL user disagrees with enrollment"
    );
    let result = wsl.output(&["/usr/bin/sha256sum", "--", program], deadline)?;
    ensure!(
        result.split_ascii_whitespace().next() == Some(digest),
        "WSL participant hash disagrees with the signed release"
    );
    Ok(())
}
