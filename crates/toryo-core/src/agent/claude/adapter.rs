//! Run the native Claude Code CLI for a Toryo job.

use crate::agent::AgentRun;
use crate::{AgentRequest, Error, RunOutcome};
use std::{ffi::OsString, path::Path};

#[cfg(any(unix, windows))]
use super::{
    ClaudeLaunch, ClaudePermissionMode, ClaudeProcess, ClaudeStreamDecoder, ClaudeStreamEvent,
};
#[cfg(any(unix, windows))]
use crate::agent::AgentCommand;
#[cfg(any(unix, windows))]
use crate::{AgentCommandResult, AgentEvent, EffectiveAgentSettings, JobEnd, Mode, StopReason};
#[cfg(any(unix, windows))]
use std::{fs::File, io::Write, time::Duration};

/// Claude Code executable supplied by the embedding host.
#[derive(Clone, Debug)]
pub struct ClaudeAdapter {
    executable: OsString,
}

impl Default for ClaudeAdapter {
    fn default() -> Self {
        Self::new("claude")
    }
}

impl ClaudeAdapter {
    /// Choose the CLI executable from trusted host configuration.
    pub fn new(executable: impl Into<OsString>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    pub(crate) fn validate(&self, request: &AgentRequest) -> Result<String, Error> {
        if !cfg!(any(unix, windows)) || self.executable.is_empty() {
            return Err(Error::AgentSettings(
                "Claude Code supervision is unavailable".into(),
            ));
        }
        if request.model.contains('\0') {
            return Err(Error::InvalidInput);
        }
        if request.fast || request.codex_approval.is_some() || request.mcp_tools.is_some() {
            return Err(Error::AgentSettings(
                "unsupported Claude Code job settings".into(),
            ));
        }
        if request
            .effort
            .as_deref()
            .is_some_and(|level| !matches!(level, "low" | "medium" | "high" | "xhigh" | "max"))
        {
            return Err(Error::AgentSettings(
                "unknown Claude Code effort level".into(),
            ));
        }
        Ok(request.model.clone())
    }

    pub(crate) fn run(
        &self,
        run: &AgentRun<'_>,
        cwd: &Path,
        stdout: &Path,
        stderr: &Path,
    ) -> (RunOutcome, bool) {
        #[cfg(any(unix, windows))]
        {
            #[cfg(windows)]
            let cwd = &crate::windows::native_path(cwd);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let (Ok(runtime), Ok(mut stdout), Ok(mut stderr)) =
                (runtime, File::create_new(stdout), File::create_new(stderr))
            {
                return runtime.block_on(self.run_commands(run, cwd, &mut stdout, &mut stderr));
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (run, cwd, stdout, stderr);
        (RunOutcome::StartFailed, false)
    }

    #[cfg(any(unix, windows))]
    async fn run_commands(
        &self,
        run: &AgentRun<'_>,
        cwd: &Path,
        stdout: &mut File,
        stderr: &mut File,
    ) -> (RunOutcome, bool) {
        let mut session = None;
        let mut previous = None;
        let mut outcome = RunOutcome::Stopped { started: false };
        let mut writable = false;
        loop {
            let command = match run.next(previous.take()) {
                Ok(Some(command)) => command,
                Ok(None) => return (outcome, writable),
                Err(_) => return (RunOutcome::Unknown { started: true }, writable),
            };
            let mut turn = Turn {
                result: AgentCommandResult {
                    command: command.id,
                    permissions: command.grant,
                    effective: EffectiveAgentSettings::default(),
                    end: JobEnd::StartFailed,
                    reason: None,
                },
                session: None,
                delivered: false,
                started: false,
                stdout,
            };
            let execution = self
                .execute(run, &command, cwd, session.as_deref(), &mut turn)
                .await;
            let (end, reason) = match execution {
                Ok(end) => (end, None),
                Err((end, reason)) => (end, Some(reason)),
            };
            if let Some(reason) = &reason {
                let _ = writeln!(stderr, "{reason}");
            }
            writable |= turn.started && command.grant.permissions.mode == Mode::Writable;
            if turn.session.is_some() {
                session = turn.session.take();
            }
            turn.result.end =
                if end == JobEnd::Interrupted && run.stop.reason() == Some(StopReason::Cancel) {
                    JobEnd::Cancelled
                } else {
                    end
                };
            turn.result.reason = reason;
            outcome = match end {
                JobEnd::Interrupted => RunOutcome::Stopped {
                    started: turn.started,
                },
                JobEnd::Unknown => RunOutcome::Unknown {
                    started: turn.started,
                },
                JobEnd::Exit(code) => RunOutcome::Exit(code),
                // Preserve the command's specific end and its diagnostic log.
                _ => RunOutcome::Exit(1),
            };
            previous = Some(turn.result);
        }
    }

    #[cfg(any(unix, windows))]
    async fn execute(
        &self,
        run: &AgentRun<'_>,
        command: &AgentCommand,
        cwd: &Path,
        resume: Option<&str>,
        turn: &mut Turn<'_>,
    ) -> Result<JobEnd, (JobEnd, String)> {
        if let Some(reason) = &command.denied {
            return Err((JobEnd::ConditionsChanged, reason.clone()));
        }
        if run.stop.reason().is_some() {
            return Ok(JobEnd::Interrupted);
        }
        let (request, model) = run.settings();
        let grant = command.grant.permissions;
        let launch = ClaudeLaunch {
            model: model.to_owned(),
            resume: resume.map(str::to_owned),
            permission_mode: Some(match grant.mode {
                Mode::ReadOnly => ClaudePermissionMode::Plan,
                Mode::Writable => ClaudePermissionMode::AcceptEdits,
            }),
            restricted: !grant.allow_network,
            unattended: true,
            effort: request.effort.clone(),
            ..Default::default()
        };
        let mut process = ClaudeProcess::start(&self.executable, cwd, &launch)
            .map_err(|reason| (JobEnd::StartFailed, reason))?;
        turn.started = true;
        let result = async {
            process
                .send(&command.text)
                .await
                .map_err(|reason| (JobEnd::StartFailed, reason))?;
            turn.follow(run, &mut process, resume).await
        }
        .await;
        process
            .finish()
            .await
            .map_err(|reason| (JobEnd::Unknown, reason))?;
        result
    }
}

#[cfg(any(unix, windows))]
struct Turn<'a> {
    result: AgentCommandResult,
    session: Option<String>,
    delivered: bool,
    started: bool,
    stdout: &'a mut File,
}

#[cfg(any(unix, windows))]
impl Turn<'_> {
    async fn follow(
        &mut self,
        run: &AgentRun<'_>,
        process: &mut ClaudeProcess,
        resume: Option<&str>,
    ) -> Result<JobEnd, (JobEnd, String)> {
        let mut decoder = ClaudeStreamDecoder::default();
        let mut stopping = None;
        loop {
            if stopping.is_none() && run.stop.reason().is_some() {
                if process.interrupt().is_err() {
                    return Ok(JobEnd::Interrupted);
                }
                stopping = Some(tokio::time::Instant::now() + Duration::from_secs(2));
            }
            if stopping.is_some_and(|until| tokio::time::Instant::now() >= until) {
                return Ok(JobEnd::Interrupted);
            }
            let Ok(frame) = tokio::time::timeout(Duration::from_millis(100), process.next()).await
            else {
                continue;
            };
            let frame = match frame {
                Ok(Some(frame)) => frame,
                _ if stopping.is_some() => return Ok(JobEnd::Interrupted),
                Ok(None) => {
                    let end = if self.session.is_some() {
                        JobEnd::Exit(1)
                    } else {
                        JobEnd::StartFailed
                    };
                    return Err((end, "Claude stream closed before a result".into()));
                }
                Err(reason) => return Err((JobEnd::Exit(1), reason)),
            };
            if !self.delivered
                && (matches!(frame["type"].as_str(), Some("assistant" | "stream_event"))
                    || (frame["type"] == "user" && frame["isReplay"] == true)
                    || (frame["type"] == "result" && frame["is_error"] == false))
            {
                run.delivered(self.result.command).map_err(state_failure)?;
                self.delivered = true;
            }
            for event in decoder.decode(&frame) {
                match event {
                    ClaudeStreamEvent::Session { id } => {
                        if !super::launch::valid_session_id(&id)
                            || resume.is_some_and(|expected| expected != id)
                            || self.session.as_ref().is_some_and(|current| *current != id)
                        {
                            return Err((
                                JobEnd::StartFailed,
                                "Claude returned an unexpected session ID".into(),
                            ));
                        }
                        self.result.effective.model = frame["model"].as_str().map(str::to_owned);
                        self.session = Some(id);
                    }
                    ClaudeStreamEvent::Completed { success, subtype } => {
                        if stopping.is_some() {
                            return Ok(JobEnd::Interrupted);
                        }
                        if success {
                            if self.session.is_none() {
                                return Err((
                                    JobEnd::Exit(1),
                                    "Claude omitted the session ID".into(),
                                ));
                            }
                            return Ok(JobEnd::Exit(0));
                        }
                        return Err((
                            JobEnd::Exit(1),
                            format!(
                                "Claude turn failed ({})",
                                subtype.as_deref().unwrap_or("unknown result"),
                            ),
                        ));
                    }
                    event => {
                        if let ClaudeStreamEvent::Text { text } = &event {
                            self.stdout
                                .write_all(text.as_bytes())
                                .map_err(|error| (JobEnd::Exit(1), error.to_string()))?;
                        }
                        run.native(AgentEvent::Native {
                            command: self.result.command,
                            method: "claude/stream".into(),
                            details: serde_json::to_value(event)
                                .map_err(|error| (JobEnd::Exit(1), error.to_string()))?,
                        })
                        .map_err(state_failure)?;
                    }
                }
            }
        }
    }
}

#[cfg(any(unix, windows))]
fn state_failure(error: Error) -> (JobEnd, String) {
    (JobEnd::Unknown, error.to_string())
}
