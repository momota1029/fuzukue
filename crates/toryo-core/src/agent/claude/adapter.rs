//! Run the native Claude Code CLI for a Toryo job.

use crate::{AgentRequest, Error, RunOutcome};
use std::{ffi::OsString, path::Path};

#[cfg(any(unix, windows))]
use super::{ClaudeLaunch, ClaudePermissionMode, ClaudeProcess};
#[cfg(any(unix, windows))]
use crate::{AgentCommandResult, EffectiveAgentSettings, JobEnd, Mode};
use crate::agent::AgentRun;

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
    pub fn new(executable: impl Into<OsString>) -> Self {
        Self { executable: executable.into() }
    }

    pub(crate) fn validate(&self, request: &AgentRequest) -> Result<String, Error> {
        if !cfg!(any(unix, windows)) || self.executable.is_empty() {
            return Err(Error::AgentSettings("Claude Code supervision is unavailable".into()));
        }
        if request.model.contains('\0') {
            return Err(Error::InvalidInput);
        }
        if request.fast || request.effort.is_some() || request.codex_approval.is_some()
            || request.mcp_tools.is_some()
        {
            return Err(Error::AgentSettings("unsupported Claude Code job settings".into()));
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
            use std::fs::File;
            #[cfg(windows)]
            let cwd = &crate::windows::native_path(cwd);
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
            if let (Ok(runtime), Ok(_), Ok(_)) = (runtime, File::create_new(stdout), File::create_new(stderr)) {
                return runtime.block_on(self.run_command(run, cwd));
            }
        }
        #[cfg(not(any(unix, windows)))]
        let _ = (run, cwd, stdout, stderr);
        (RunOutcome::StartFailed, false)
    }

    #[cfg(any(unix, windows))]
    async fn run_command(&self, run: &AgentRun<'_>, cwd: &Path) -> (RunOutcome, bool) {
        let command = match run.next(None) {
            Ok(Some(command)) => command,
            Ok(None) => return (RunOutcome::Stopped { started: false }, false),
            Err(_) => return (RunOutcome::Unknown { started: false }, false),
        };
        let mut result = AgentCommandResult {
            command: command.id,
            permissions: command.grant,
            effective: EffectiveAgentSettings::default(),
            end: JobEnd::StartFailed,
            reason: None,
        };
        let (_, model) = run.settings();
        let writable = command.grant.permissions.mode == Mode::Writable;
        let launch = ClaudeLaunch {
            model: model.to_owned(),
            permission_mode: Some(if writable { ClaudePermissionMode::AcceptEdits } else { ClaudePermissionMode::Plan }),
            ..Default::default()
        };
        let mut started = false;
        let execution = async {
            if let Some(reason) = command.denied {
                return Err((JobEnd::ConditionsChanged, reason));
            }
            let mut process = ClaudeProcess::start(&self.executable, cwd, &launch)
                .map_err(|reason| (JobEnd::StartFailed, reason))?;
            started = true;
            let turn = async {
                process.send(&command.text).await.map_err(|reason| (JobEnd::StartFailed, reason))?;
                loop {
                    if run.stop.reason().is_some() {
                        let _ = process.interrupt();
                        return Ok(JobEnd::Interrupted);
                    }
                    let Ok(frame) = tokio::time::timeout(std::time::Duration::from_millis(100), process.next()).await
                    else { continue };
                    let frame = frame.map_err(|reason| (JobEnd::Exit(1), reason))?
                        .ok_or((JobEnd::Exit(1), "Claude stream closed before result".into()))?;
                    if frame["type"] == "result" {
                        run.delivered(command.id).map_err(|error| (JobEnd::Unknown, error.to_string()))?;
                        return Ok(JobEnd::Exit(if frame["subtype"] == "success" && frame["is_error"] == false { 0 } else { 1 }));
                    }
                }
            }.await;
            process.shutdown().await.map_err(|reason| (JobEnd::Unknown, reason))?;
            turn
        }.await;
        match execution {
            Ok(end) => result.end = end,
            Err((end, reason)) => {
                result.end = end;
                result.reason = Some(reason);
            }
        }
        let outcome = match result.end {
            JobEnd::Interrupted => RunOutcome::Stopped { started },
            JobEnd::Unknown => RunOutcome::Unknown { started },
            JobEnd::Exit(code) => RunOutcome::Exit(code),
            _ => RunOutcome::Exit(1),
        };
        let _ = run.next(Some(result));
        (outcome, started && writable)
    }
}
