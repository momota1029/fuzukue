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
        if request.fast || request.codex_approval.is_some() {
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
                resume_missing: false,
                stdout,
            };
            let execution = self
                .execute_with_recovery(run, &command, cwd, session.as_deref(), &mut turn)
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
    async fn execute_with_recovery(
        &self,
        run: &AgentRun<'_>,
        command: &AgentCommand,
        cwd: &Path,
        session: Option<&str>,
        turn: &mut Turn<'_>,
    ) -> Result<JobEnd, (JobEnd, String)> {
        let Some(source) = run.conversation.filter(|_| session.is_none()) else {
            return self.execute(run, command, cwd, session, turn).await;
        };
        let selection = run
            .entry
            .agent
            .as_ref()
            .expect("agent job")
            .model_selection();
        let resume = source.thread_id.as_deref().filter(|id| {
            source.selection.as_ref() == Some(&selection) && super::launch::valid_session_id(id)
        });
        let reason = if let Some(id) = resume {
            let result = self.execute(run, command, cwd, Some(id), turn).await;
            if turn.session.as_deref() == Some(id) {
                run.record_conversation_recovery(command.id, &source.source, None)
                    .map_err(state_failure)?;
            }
            if !turn.resume_missing || run.stop.reason().is_some() {
                return result;
            }
            "Claude Code could not find the recorded session."
        } else {
            "No saved Claude Code session matched this job's runtime, provider and model."
        };
        run.record_conversation_recovery(command.id, &source.source, Some(reason))
            .map_err(state_failure)?;
        self.execute(run, command, cwd, None, turn).await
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
        let test = run
            .entry
            .agent
            .as_ref()
            .and_then(|agent| agent.shared_test.as_ref());
        let worker = crate::build_mcp::Server::bind(run, command, test)
            .await
            .map_err(start_failure)?;
        let mut extra_mcp_servers = serde_json::Map::new();
        let target = run.cargo_target(command.grant.permissions.mode).map_err(state_failure)?;
        let _cache = target.as_deref().map(|target| crate::build_cache::Use::open(target, false))
            .transpose().map_err(|error| start_failure(error.to_string()))?;
        let mut extra_mcp_env = std::collections::BTreeMap::new();
        if let Some(target) = &target {
            let target = target.to_str().ok_or_else(|| start_failure("Cargo target must be Unicode".into()))?;
            for name in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
                extra_mcp_env.insert(name.into(), target.into());
            }
        }
        let mut tools = Vec::new();
        let mut approved = Vec::new();
        let (mcp, worker_name) = if let Some(scoped_tools) = &request.mcp_tools {
            let connection = run
                .inner
                .lock()
                .map_err(state_failure)?
                .agent_mcp
                .get(&run.entry.job.id)
                .cloned()
                .ok_or_else(|| start_failure("Scoped MCP connection is unavailable".into()))?;
            tools.extend(scoped_tools.iter().map(|tool| format!("mcp__toryo__{tool}")));
            approved.extend(request.mcp_auto_approve.iter().map(|tool| format!("mcp__toryo__{tool}")));
            extra_mcp_servers.insert("toryo_reports".into(), serde_json::json!({
                "type":"http","alwaysLoad":true,"url":"${TORYO_REPORTS_MCP_URL}",
                "headers":{"Authorization":"${TORYO_REPORTS_MCP_AUTH}"}
            }));
            extra_mcp_env.insert("TORYO_REPORTS_MCP_URL".into(), worker.connection.url.clone());
            extra_mcp_env.insert("TORYO_REPORTS_MCP_AUTH".into(), format!("Bearer {}", worker.connection.bearer));
            (connection, "toryo_reports")
        } else {
            (worker.connection.clone(), "toryo")
        };
        let builtin = worker.tools.iter().map(|tool| format!("mcp__{worker_name}__{tool}"));
        tools.extend(builtin.clone());
        approved.extend(builtin);
        let instructions = [
            run.investigation,
            Some(crate::build_mcp::REPORT_INSTRUCTIONS),
            test.map(|_| {
                "Use mcp__toryo__run_tests to run the owner-selected tests on your current changes."
            }),
            request.developer_instructions.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        let mut prompt = tempfile::NamedTempFile::new_in(run.inner.store.job(run.entry))
            .map_err(|error| start_failure(error.to_string()))?;
        prompt.write_all(instructions.as_bytes())
            .map_err(|error| start_failure(error.to_string()))?;
        let grant = command.grant.permissions;
        let launch = ClaudeLaunch {
            model: model.to_owned(),
            resume: resume.map(str::to_owned),
            permission_mode: Some(match grant.mode {
                Mode::ReadOnly => ClaudePermissionMode::Plan,
                Mode::Writable if request.claude_manual => ClaudePermissionMode::Manual,
                Mode::Writable => ClaudePermissionMode::AcceptEdits,
            }),
            restricted: !grant.allow_network,
            unattended: !request.claude_prompts,
            prompt_on_stdio: request.claude_prompts,
            effort: request.effort.clone(),
            mcp: Some(mcp),
            extra_mcp_servers,
            extra_mcp_env,
            allowed_mcp_tools: approved,
            system_prompt_file: Some(prompt.path().to_owned()),
            ..Default::default()
        };
        let mut process = ClaudeProcess::start(&self.executable, cwd, &launch)
            .map_err(|reason| (JobEnd::StartFailed, reason))?;
        turn.started = true;
        let result = async {
            let skills = run.entry.skills.skills();
            let files = if command.id.0 == 1 { run.attachments() } else { Vec::new() };
            if skills.is_empty() && files.is_empty() {
                process.send(&command.text).await.map_err(start_failure)?;
            } else {
                use serde_json::json;
                let mut content: Vec<_> = skills
                    .iter()
                    .map(|skill| {
                        json!({
                            "type": "text",
                            "text": format!("Selected job skill ({}/{}):\n\n{}",
                                skill.extension_id, skill.element_id, skill.content),
                        })
                    })
                    .collect();
                content.push(json!({"type":"text","text":command.text}));
                for (file, path) in files {
                    if let Some(image) = ClaudeProcess::image_content(&path, &file.media_type, file.size)
                        .await.map_err(start_failure)?
                    {
                        content.push(image);
                    }
                }
                process
                    .send_content(&serde_json::Value::Array(content))
                    .await
                    .map_err(start_failure)?;
            }
            turn.follow(run, &mut process, &launch, &tools).await
        }
        .await;
        let cleanup = if matches!(result, Err((JobEnd::StartFailed | JobEnd::Unknown, _)))
            || (cfg!(windows) && run.stop.reason().is_some())
        {
            process.shutdown().await
        } else {
            process.finish().await
        };
        cleanup.map_err(|reason| (JobEnd::Unknown, reason))?;
        result
    }
}

#[cfg(any(unix, windows))]
struct Turn<'a> {
    result: AgentCommandResult,
    session: Option<String>,
    delivered: bool,
    started: bool,
    resume_missing: bool,
    stdout: &'a mut File,
}

#[cfg(any(unix, windows))]
impl Turn<'_> {
    async fn follow(
        &mut self,
        run: &AgentRun<'_>,
        process: &mut ClaudeProcess,
        launch: &ClaudeLaunch,
        tools: &[String],
    ) -> Result<JobEnd, (JobEnd, String)> {
        let mut decoder = ClaudeStreamDecoder::default();
        let mut prompts = super::prompts::Prompts::default();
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
            if launch.prompt_on_stdio && stopping.is_none() {
                prompts.deliver(run, process).await?;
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
            if launch.prompt_on_stdio && prompts.receive(
                run,
                self.result.command,
                process,
                &frame,
                stopping.is_none() && matches!(
                    launch.permission_mode,
                    Some(ClaudePermissionMode::Manual | ClaudePermissionMode::AcceptEdits)
                ),
            ).await? {
                continue;
            }
            if !self.delivered
                && self.session.is_none()
                && launch.resume.is_some()
                && frame["type"] == "result"
                && frame["is_error"] == true
                && frame["startup_failure_reason"] == "resume_target_not_found"
                && frame["num_turns"].as_u64() == Some(0)
            {
                self.resume_missing = true;
                return Err(start_failure(
                    "Claude Code could not find the recorded session.".into(),
                ));
            }
            if !self.delivered
                && (matches!(frame["type"].as_str(), Some("assistant" | "stream_event"))
                    || (frame["type"] == "user" && frame["isReplay"] == true)
                    || (frame["type"] == "result" && frame["is_error"] == false))
            {
                run.delivered(self.result.command).map_err(state_failure)?;
                self.delivered = true;
            }
            if frame["type"] == "rate_limit_event" {
                use fuzukue_server_protocol::rate_limits::{self, RateLimits};
                run.rate_limits(self.result.command, RateLimits::claude_event(&frame, rate_limits::now()))
                    .map_err(state_failure)?;
            }
            for event in decoder.decode(&frame) {
                match event {
                    ClaudeStreamEvent::Session { id } => {
                        if !super::launch::valid_session_id(&id)
                            || launch
                                .resume
                                .as_ref()
                                .is_some_and(|expected| *expected != id)
                            || self.session.as_ref().is_some_and(|current| *current != id)
                        {
                            return Err((
                                JobEnd::StartFailed,
                                "Claude returned an unexpected session ID".into(),
                            ));
                        }
                        verify_launch(&frame, launch, tools).map_err(start_failure)?;
                        run.record_claude_session(&id).map_err(state_failure)?;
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
                        tokio::task::yield_now().await;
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

#[cfg(any(unix, windows))]
fn start_failure(reason: String) -> (JobEnd, String) {
    (JobEnd::StartFailed, reason)
}

#[cfg(any(unix, windows))]
fn verify_launch(
    frame: &serde_json::Value,
    launch: &ClaudeLaunch,
    tools: &[String],
) -> Result<(), String> {
    if let (Some(actual), Some(expected)) =
        (frame["permissionMode"].as_str(), launch.permission_mode)
    {
        if actual != expected.argument() {
            return Err("Claude initialized in an unexpected permission mode".into());
        }
    }
    let servers = frame["mcp_servers"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut expected: std::collections::BTreeSet<_> =
        launch.extra_mcp_servers.keys().map(String::as_str).collect();
    if launch.mcp.is_some() {
        expected.insert(launch.mcp_name.unwrap_or("toryo"));
    }
    if servers.len() != expected.len()
        || servers.iter().any(|server| {
            server["status"] != "connected"
                || !server["name"].as_str().is_some_and(|name| expected.remove(name))
        })
    {
        return Err("Claude did not connect exclusively to the job's MCP servers".into());
    }
    let actual: std::collections::BTreeSet<_> = frame["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().filter(|name| name.starts_with("mcp__")))
        .collect();
    if actual.len() != tools.len()
        || tools
            .iter()
            .any(|name| !actual.contains(name.as_str()))
    {
        return Err("Claude MCP tools did not match the job's grants".into());
    }
    Ok(())
}
