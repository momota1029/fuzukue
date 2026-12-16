//! Codex app-server over stdio. Protocol fields are checked against native replies.

#[cfg(any(unix, windows))]
use super::{AgentCommand, AgentCommandResult, AgentEvent, AgentInput, AgentInputId};
use super::{AgentRequest, AgentRun, ModelProvider};
#[cfg(any(unix, windows))]
use crate::{EffectiveAgentSettings, JobEnd, Mode};
use crate::{Error, RunOutcome};
#[cfg(any(unix, windows))]
use serde_json::{json, Value};
use std::ffi::OsString;
use std::path::Path;

#[cfg(any(unix, windows))]
mod steering;
#[cfg(any(unix, windows))]
mod transport;
#[cfg(any(unix, windows))]
pub use transport::Server as CodexTransport;

// Codex waits for a reply across admission, copying, execution and cleanup.
// This allowance is never added to the command's millisecond limit.
fn test_tool_timeout_sec(command_timeout_ms: u64) -> u64 {
    const RESPONSE_ALLOWANCE_SEC: u64 = 600;
    command_timeout_ms / 1_000 + RESPONSE_ALLOWANCE_SEC
}

#[test]
fn configured_test_tool_timeout_is_separate_from_execution() {
    assert_eq!(test_tool_timeout_sec(600), 600);
    assert_eq!(test_tool_timeout_sec(600_000), 1_200);
}

#[derive(Clone, Debug)]
pub struct CodexAdapter {
    executable: OsString,
    developer_instructions: Option<String>,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new("codex")
    }
}

impl CodexAdapter {
    /// Use an executable selected by the trusted embedding host.
    pub fn new(executable: impl Into<OsString>) -> Self {
        Self {
            executable: executable.into(),
            developer_instructions: None,
        }
    }

    /// Configure host instructions through Codex's developer-instruction field.
    pub fn with_developer_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.developer_instructions = Some(instructions.into());
        self
    }

    pub(crate) fn validate(&self, cwd: &Path, request: &AgentRequest, provider: ModelProvider) -> Result<String, Error> {
        #[cfg(any(unix, windows))]
        {
            if cwd.to_str().is_none() {
                return Err(Error::AgentSettings(
                    "Codex requires a Unicode working directory".into(),
                ));
            }
            let runtime = runtime().map_err(Error::AgentSettings)?;
            runtime.block_on(async {
                let mut rpc =
                    transport::Server::start(self, cwd, None, provider, None).map_err(Error::AgentSettings)?;
                let result = async {
                    rpc.initialize().await?;
                    if provider == ModelProvider::Openrouter {
                        Ok(request.model.clone())
                    } else {
                        native_model(&mut rpc, &request.model, request.fast, request.effort.as_deref()).await
                    }
                }
                .await;
                match (result, rpc.shutdown().await) {
                    (Ok(model), Ok(())) => Ok(model),
                    (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(Error::AgentSettings(error)),
                    (Err(error), Err(cleanup)) => Err(Error::AgentSettings(format!(
                        "{error}. Codex cleanup also failed: {cleanup}"
                    ))),
                }
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (cwd, request, provider, &self.executable);
            Err(Error::AgentSettings(
                "Codex app-server supervision is unavailable on this platform".into(),
            ))
        }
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
            let prepared = (|| {
                let runtime = runtime()?;
                let stdout = std::fs::File::create_new(stdout).map_err(|e| e.to_string())?;
                let stderr = std::fs::File::create_new(stderr).map_err(|e| e.to_string())?;
                Ok::<_, String>((runtime, stdout, stderr))
            })();
            match prepared {
                Ok((runtime, mut stdout, stderr)) => {
                    runtime.block_on(self.run_commands(run, cwd, &mut stdout, &stderr))
                }
                Err(_) => (RunOutcome::StartFailed, false),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (run, cwd, stdout, stderr);
            (RunOutcome::StartFailed, false)
        }
    }

    #[cfg(any(unix, windows))]
    async fn run_commands(
        &self,
        run: &AgentRun<'_>,
        cwd: &Path,
        log: &mut std::fs::File,
        stderr: &std::fs::File,
    ) -> (RunOutcome, bool) {
        let mut thread = None;
        let mut previous = None;
        let mut outcome = RunOutcome::Stopped { started: true };
        let mut writable = false;
        loop {
            let command = match run.next(previous.take()) {
                Ok(Some(command)) => command,
                Ok(None) => return (outcome, writable),
                Err(_) => return (RunOutcome::Unknown { started: true }, writable),
            };
            let mut result = AgentCommandResult {
                command: command.id,
                permissions: command.grant,
                effective: EffectiveAgentSettings::default(),
                end: JobEnd::StartFailed,
                reason: None,
            };
            let mut turn_started = false;
            let command_outcome = self
                .execute_command(
                    run,
                    &command,
                    cwd,
                    log,
                    stderr,
                    &mut thread,
                    &mut result.effective,
                    &mut turn_started,
                )
                .await;
            writable |= turn_started && command.grant.permissions.mode == Mode::Writable;
            let (end, reason) = match command_outcome {
                Ok(end) => (end, None),
                Err(Failure::Stopped) => {
                    (JobEnd::Interrupted, Some("Codex turn was stopped".into()))
                }
                Err(Failure::Changed(reason)) => (JobEnd::ConditionsChanged, Some(reason)),
                Err(Failure::Turn(reason)) => (JobEnd::Exit(1), Some(reason)),
                Err(Failure::Startup(reason) | Failure::McpIsolation(reason)) => {
                    (JobEnd::StartFailed, Some(reason))
                }
                Err(Failure::UnconfirmedStop(reason)) => (JobEnd::Unknown, Some(reason)),
                Err(Failure::ExtraMcpServers(_)) => (
                    JobEnd::StartFailed,
                    Some("Codex has MCP servers outside the Toryo job's grants".into()),
                ),
            };
            result.end = if end == JobEnd::Interrupted
                && run.stop.reason() == Some(crate::StopReason::Cancel)
            {
                JobEnd::Cancelled
            } else {
                end
            };
            result.reason = reason;
            outcome = match end {
                JobEnd::Exit(code) => RunOutcome::Exit(code),
                JobEnd::Interrupted => RunOutcome::Stopped { started: true },
                JobEnd::Unknown => RunOutcome::Unknown { started: true },
                // Both logs exist even when startup or a boundary check fails.
                _ => RunOutcome::Exit(1),
            };
            previous = Some(result);
        }
    }

    #[cfg(any(unix, windows))]
    #[allow(clippy::too_many_arguments)]
    async fn execute_command(
        &self,
        run: &AgentRun<'_>,
        command: &AgentCommand,
        cwd: &Path,
        log: &mut std::fs::File,
        stderr: &std::fs::File,
        thread: &mut Option<String>,
        effective: &mut EffectiveAgentSettings,
        turn_started: &mut bool,
    ) -> Result<JobEnd, Failure> {
        if let Some(reason) = &command.denied {
            return Err(Failure::Changed(reason.clone()));
        }
        if run.stop.reason().is_some() {
            return Err(Failure::Stopped);
        }
        let target = run.cargo_target(command.grant.permissions.mode)
            .map_err(|error| Failure::Startup(error.to_string()))?;
        let _cache = target.as_deref().map(|target| crate::build_cache::Use::open(target, false))
            .transpose().map_err(|error| Failure::Startup(error.to_string()))?;
        let recovery = run.conversation.filter(|_| thread.is_none());
        let mut resume = recovery.and_then(|source| {
            (source.selection.as_ref().is_some_and(|model| model.provider == run.provider()))
                .then_some(source.thread_id.as_deref())
                .flatten()
                .map(|id| (&source.source, id))
        });
        if let Some(source) = recovery.filter(|_| resume.is_none()) {
            record_conversation_recovery(
                run,
                command,
                &source.source,
                Some(if source.thread_id.is_some() && source.selection.as_ref().is_some_and(|model| model.provider != run.provider()) {
                    "The saved conversation used a different provider; starting a new conversation."
                } else {
                    "No saved Codex conversation was available."
                }),
            )?;
        }
        let mut disabled_mcp = serde_json::Map::new();
        loop {
            if run.stop.reason().is_some() {
                return Err(Failure::Stopped);
            }
            let stderr = stderr
                .try_clone()
                .map_err(|e| Failure::Startup(e.to_string()))?;
            let mut rpc =
                transport::Server::start(self, cwd, Some(stderr), run.provider(), target.as_deref()).map_err(Failure::Startup)?;
            let result = execute_turn(
                &mut rpc,
                run,
                command,
                cwd,
                thread,
                resume,
                effective,
                log,
                turn_started,
                self.developer_instructions.as_deref(),
                &disabled_mcp,
                target.as_deref(),
            )
            .await;
            let limits = publish_rate_limits(&mut rpc, run, command.id);
            // Give Codex a chance to record interruption before stopping its process tree.
            rpc.shutdown().await.map_err(Failure::UnconfirmedStop)?;
            limits?;
            match (resume, result) {
                (_, Err(Failure::ExtraMcpServers(disabled)))
                    if disabled_mcp.is_empty() && run.stop.reason().is_none() =>
                {
                    disabled_mcp = disabled;
                }
                (Some((source, _)), Err(Failure::Startup(_))) if run.stop.reason().is_none() => {
                    record_conversation_recovery(
                        run,
                        command,
                        source,
                        Some("Codex could not resume the saved conversation with this job's settings."),
                    )?;
                    resume = None;
                }
                (_, result) => return result,
            }
        }
    }
}

#[cfg(any(unix, windows))]
fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
}

#[cfg(any(unix, windows))]
async fn native_model(
    rpc: &mut transport::Server,
    requested: &str,
    fast: bool,
    effort: Option<&str>,
) -> Result<String, String> {
    let mut cursor = Value::Null;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let page = rpc
            .call(
                "model/list",
                json!({"includeHidden":true, "cursor":cursor}),
                None,
            )
            .await?;
        let models = page["data"]
            .as_array()
            .ok_or("Codex returned an invalid model catalog")?;
        if let Some(model) = models
            .iter()
            .find(|model| model["id"] == requested || model["model"] == requested)
        {
            if fast {
                let advertises_fast = model["serviceTiers"]
                    .as_array()
                    .is_some_and(|tiers| tiers.iter().any(|tier| tier["id"] == "priority"))
                    || model["additionalSpeedTiers"]
                        .as_array()
                        .is_some_and(|tiers| tiers.iter().any(|tier| tier == "priority"));
                if !advertises_fast {
                    return Err(format!("Codex model {requested} does not advertise Fast"));
                }
            }
            if let Some(effort) = effort {
                let supported = model["supportedReasoningEfforts"].as_array()
                    .is_some_and(|values| values.iter().any(|value| value["reasoningEffort"] == effort));
                if !supported {
                    return Err(format!("Codex model {requested} does not support effort {effort}"));
                }
            }
            return model["model"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| "Codex catalog omitted the model name".into());
        }
        cursor = page["nextCursor"].clone();
        let Some(next) = cursor.as_str() else {
            return Err(format!("Codex model {requested} is unavailable"));
        };
        if !seen.insert(next.to_owned()) {
            return Err("Codex repeated a model catalog cursor".into());
        }
    }
}

#[cfg(any(unix, windows))]
enum Failure {
    Startup(String),
    McpIsolation(String),
    Turn(String),
    Changed(String),
    Stopped,
    UnconfirmedStop(String),
    ExtraMcpServers(serde_json::Map<String, Value>),
}

#[cfg(any(unix, windows))]
fn record_conversation_recovery(
    run: &AgentRun<'_>,
    command: &AgentCommand,
    source: &crate::JobId,
    fallback_reason: Option<&str>,
) -> Result<(), Failure> {
    run.record_conversation_recovery(command.id, source, fallback_reason)
    .map_err(|error| Failure::Changed(error.to_string()))
}

#[cfg(any(unix, windows))]
fn profile_mcp_overrides(
    profile: &Value,
    granted: impl Fn(&str) -> bool,
) -> Option<serde_json::Map<String, Value>> {
    let registrations = profile["config"]["mcp_servers"].as_object()?;
    if registrations
        .iter()
        .any(|(name, config)| name.is_empty() || !config.is_object())
    {
        return None;
    }
    Some(
        registrations
            .keys()
            .filter(|name| !granted(name))
            .map(|name| (name.clone(), json!({"enabled":false})))
            .collect(),
    )
}

#[cfg(any(unix, windows))]
fn is_suppressed_mcp(server: &Value, disabled_mcp: &serde_json::Map<String, Value>) -> bool {
    server["runtimeStatus"] == "disabled"
        && server["name"].as_str().is_some_and(|name| disabled_mcp.contains_key(name))
        && server["pluginId"].is_null()
        && server["environmentId"].is_null()
        && server["tools"].as_object().is_some_and(|tools| tools.is_empty())
        && server["toolsError"].is_null()
        && (!cfg!(target_os = "macos")
            || ["resources", "resourceTemplates"].into_iter().all(|key| {
                server.get(key).is_none_or(|value| value.as_array().is_some_and(Vec::is_empty))
            }))
}

#[cfg(all(test, target_os = "macos"))]
mod mcp_tests {
    use super::*;

    #[test]
    fn macos_mcp_overrides_use_only_ungranted_names() {
        let profile = json!({"config": {"mcp_servers": {
            "personal": {"enabled":true, "bearer_token_env_var":"FIXTURE_TOKEN"},
            "already-disabled": {"enabled":false},
            "toryo": {"enabled":false},
            "fuzukue": {"enabled":false}
        }}});
        let mut expected = json!({"personal":{"enabled":false}, "already-disabled":{"enabled":false}});
        let scoped = profile_mcp_overrides(&profile, |name| matches!(name, "toryo" | "fuzukue"));
        assert_eq!(scoped.map(Value::Object), Some(expected.clone()));
        expected["fuzukue"] = json!({"enabled":false});
        let ordinary = profile_mcp_overrides(&profile, |name| name == "toryo");
        assert_eq!(ordinary.map(Value::Object), Some(expected));

        let empty = json!({"config":{"mcp_servers":{}}});
        assert_eq!(profile_mcp_overrides(&empty, |_| false).map(Value::Object), Some(json!({})));
        for invalid in [
            json!({"config":{}}),
            json!({"config":{"mcp_servers":[]}}),
            json!({"config":{"mcp_servers":{"personal":null}}}),
        ] {
            assert!(profile_mcp_overrides(&invalid, |_| false).is_none());
        }
    }

    #[test]
    fn macos_mcp_ignores_only_confirmed_empty_suppressions() {
        let disabled_mcp = serde_json::Map::from_iter([("personal".into(), json!({"enabled":false}))]);
        let row = json!({"name":"personal", "runtimeStatus":"disabled", "tools":{}});
        assert!(is_suppressed_mcp(&row, &disabled_mcp));
        for (field, value) in [
            ("name", json!("unregistered")),
            ("runtimeStatus", json!("enabled")),
            ("tools", json!({"personal_tool":{}})),
            ("tools", Value::Null),
            ("toolsError", json!("could not list tools")),
            ("pluginId", json!("plugin")),
            ("environmentId", json!("environment")),
            ("resources", json!([{"uri":"fixture://personal"}])),
            ("resourceTemplates", json!([{"uriTemplate":"fixture://{name}"}])),
        ] {
            let mut invalid = row.clone();
            invalid[field] = value;
            assert!(!is_suppressed_mcp(&invalid, &disabled_mcp), "{field}");
        }
    }
}

#[cfg(any(unix, windows))]
#[allow(clippy::too_many_arguments)]
async fn execute_turn(
    rpc: &mut transport::Server,
    run: &AgentRun<'_>,
    command: &AgentCommand,
    cwd: &Path,
    thread: &mut Option<String>,
    recovery: Option<(&crate::JobId, &str)>,
    effective: &mut EffectiveAgentSettings,
    log: &mut std::fs::File,
    turn_started: &mut bool,
    developer_instructions: Option<&str>,
    disabled_mcp: &serde_json::Map<String, Value>,
    target: Option<&Path>,
) -> Result<JobEnd, Failure> {
    let test = run.entry.agent.as_ref().and_then(|a| a.shared_test.as_ref());
    let worker = crate::build_mcp::Server::bind(run, command, test)
        .await
        .map_err(Failure::Startup)?;
    let (request, _) = run.settings();
    let scoped = if let Some(tools) = &request.mcp_tools {
        let connection = run.inner.lock()
            .map_err(|_| Failure::Startup("Toryo runtime unavailable".into()))?
            .agent_mcp.get(&run.entry.job.id).cloned()
            .ok_or_else(|| Failure::Startup("Scoped MCP connection is unavailable".into()))?;
        Some((connection, tools))
    } else {
        None
    };
    let mut mcp = vec![("toryo", &worker.connection, &worker.tools, &worker.tools)];
    if let Some((connection, tools)) = &scoped {
        mcp.push(("fuzukue", connection, tools, &request.mcp_auto_approve));
    }
    let startup_error = |error| {
        if run.stop.reason().is_some() {
            Failure::Stopped
        } else {
            Failure::Startup(error)
        }
    };
    rpc.initialize().await.map_err(startup_error)?;
    let cwd = cwd
        .to_str()
        .ok_or_else(|| startup_error("Codex requires a Unicode working directory".into()))?;
    let disabled_mcp = if cfg!(target_os = "macos") {
        // An empty override merges with the profile. Read registration names
        // before opening a thread and discard the returned configuration.
        let overrides = rpc
            .call("config/read", json!({"cwd":cwd, "includeLayers":false}), Some(run.stop))
            .await
            .ok()
            .and_then(|profile| profile_mcp_overrides(&profile, |name| {
                mcp.iter().any(|(granted, ..)| *granted == name)
            }));
        overrides.ok_or_else(|| {
            if run.stop.reason().is_some() {
                Failure::Stopped
            } else {
                Failure::McpIsolation("Codex did not provide a valid MCP registration map".into())
            }
        })?
    } else {
        disabled_mcp.clone()
    };
    let plan = async {
        let (request, expected) = run.settings();
        let model = if run.provider() == ModelProvider::Openrouter {
            expected.to_owned()
        } else {
            native_model(rpc, expected, request.fast, request.effort.as_deref()).await?
        };
        if model != expected {
            return Err(format!("Codex catalog remapped {expected} to {model}"));
        }
        let grant = command.grant.permissions;
        let sandbox = match grant.mode {
            Mode::ReadOnly => "read-only",
            Mode::Writable => "workspace-write",
        };
        let service_tier = if request.fast { "priority" } else { "default" };
        let approval = request.codex_approval.unwrap_or(super::CodexApproval::OnRequest).native_policy();
        let mut params = json!({
            "model":model, "serviceTier":service_tier, "cwd":cwd, "runtimeWorkspaceRoots":[cwd],
            "approvalPolicy":approval, "approvalsReviewer":"user", "sandbox":sandbox,
            "config": {"mcp_servers": disabled_mcp, "sandbox_workspace_write": {
                "writable_roots": target.iter().collect::<Vec<_>>(), "network_access": grant.allow_network,
                "exclude_tmpdir_env_var":true, "exclude_slash_tmp":true
            }}
        });
        if run.provider() == ModelProvider::Openrouter {
            params["modelProvider"] = json!("openrouter");
        }
        for &(server_name, connection, tools, approved_tools) in &mcp {
            let approved: serde_json::Map<String, Value> = approved_tools.iter()
                .map(|name| (name.clone(), json!({"approval_mode":"approve"}))).collect();
            params["config"]["mcp_servers"][server_name] = json!({
                "url": connection.url,
                "http_headers": {"Authorization": format!("Bearer {}", connection.bearer)},
                "enabled_tools": tools,
                "tools": approved
            });
            if cfg!(target_os = "macos") {
                params["config"]["mcp_servers"][server_name]["enabled"] = json!(true);
            }
        }
        if let Some(test) = test {
            params["config"]["mcp_servers"]["toryo"]["tool_timeout_sec"] =
                json!(test_tool_timeout_sec(test.timeout));
        }
        let instructions = [
            run.investigation,
            Some(crate::build_mcp::REPORT_INSTRUCTIONS),
            test.map(|_| "Use the Toryo run_tests MCP tool for builds and tests. It tests your current changes in the shared build environment."),
            developer_instructions,
            request.developer_instructions.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        params["developerInstructions"] = json!(instructions);
        let resume_id = recovery.map(|(_, id)| id).or(thread.as_deref());
        let opened = if let Some(id) = resume_id {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            rpc.call("thread/resume", params, Some(run.stop)).await?
        } else {
            params["allowProviderModelFallback"] = json!(false);
            rpc.call("thread/start", params, Some(run.stop)).await?
        };
        if run.provider() == ModelProvider::Openrouter && opened["modelProvider"] != "openrouter" {
            return Err("Codex did not confirm the OpenRouter provider".into());
        }
        verify_thread(
            &opened,
            resume_id,
            &model,
            service_tier,
            cwd,
            command,
            &approval,
            target,
        )?;
        let id = opened["thread"]["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("Codex omitted the thread ID")?
            .to_owned();
        Ok::<_, String>((id, model))
    };
    let (thread_id, model) = plan.await.map_err(startup_error)?;
    let verify_mcp = async {
        let servers = rpc
            .call(
                "mcpServerStatus/list",
                json!({
                    "threadId":thread_id, "detail":"toolsAndAuthOnly"
                }),
                Some(run.stop),
            )
            .await
            .map_err(|error| {
                if cfg!(target_os = "macos") {
                    "Codex could not read the job's MCP status".into()
                } else {
                    error
                }
            })?;
        let listed = servers["data"].as_array().ok_or("Codex returned invalid MCP status")?;
        if !servers["nextCursor"].is_null() {
            return Err("Codex MCP server list was incomplete".into());
        }
        // Codex reports disabled registrations as well as live servers.
        let listed: Vec<_> = listed.iter()
            .filter(|server| !is_suppressed_mcp(server, &disabled_mcp))
            .collect();
        // An empty map merges with the profile in native Codex. Retry once
        // with explicit per-thread disables, before delivering any input.
        if disabled_mcp.is_empty() {
            let disabled: serde_json::Map<_, _> = listed.iter().filter_map(|server| {
                let name = server["name"].as_str()?;
                let granted = mcp.iter().any(|(allowed, ..)| *allowed == name);
                if granted || !server["pluginId"].is_null() || !server["environmentId"].is_null() {
                    return None;
                }
                Some((name.to_owned(), json!({"enabled":false})))
            }).collect();
            if !disabled.is_empty() {
                return Ok(Some(disabled));
            }
        }
        let mismatch = "Codex has MCP servers or tools outside the Toryo job's grants";
        if listed.len() != mcp.len() {
            return Err(format!("{mismatch}: unexpected server count ({})", listed.len()));
        }
        for &(name, connection, tools, _) in &mcp {
            let server = listed.iter().find(|server| server["name"] == name)
                .ok_or_else(|| format!("{mismatch}: missing server {name}"))?;
            let origin_matches = url::Url::parse(&connection.url).ok()
                .is_some_and(|url| server["httpOrigin"] == url.origin().ascii_serialization());
            if !origin_matches || !server["pluginId"].is_null() || !server["environmentId"].is_null() {
                return Err(format!("{mismatch}: server identity or origin did not match"));
            }
            if !server["toolsError"].is_null() {
                return Err("Codex could not discover tools on the job's MCP server".into());
            }
            if !server["tools"].as_object().is_some_and(|actual|
                actual.len() == tools.len() && tools.iter().all(|name| actual.contains_key(name)))
            {
                return Err(format!("{mismatch}: the tool catalog did not match"));
            }
        }
        Ok(None)
    };
    let disabled = verify_mcp.await.map_err(|error| match startup_error(error) {
        Failure::Startup(error) if cfg!(target_os = "macos") => Failure::McpIsolation(error),
        failure => failure,
    })?;
    if let Some(disabled) = disabled {
        return Err(Failure::ExtraMcpServers(disabled));
    }
    if run.stop.reason().is_some() {
        return Err(Failure::Stopped);
    }
    run.record_codex_thread(&thread_id)
        .map_err(|error| Failure::Startup(error.to_string()))?;
    *thread = Some(thread_id.clone());
    if let Some((source, _)) = recovery {
        record_conversation_recovery(run, command, source, None)?;
    }
    // The native response verified the thread settings. A turn inherits them.
    // Starting a turn can consume the input before the response reaches this process.
    *turn_started = true;
    let mut input = Vec::new();
    for skill in run.entry.skills.skills() {
        input.push(json!({
            "type": "text",
            "text": format!(
                "Selected job skill ({}/{}):\n\n{}",
                skill.extension_id, skill.element_id, skill.content
            ),
            "text_elements": []
        }));
    }
    input.push(json!({"type":"text","text":command.text,"text_elements":[]}));
    if command.id.0 == 1 {
        input.extend(run.attachments().into_iter().filter(|(file, _)| file.is_image())
            .map(|(_, path)| json!({"type":"localImage","path":path})));
    }
    let mut params = json!({"threadId":thread_id, "input":input});
    let request = run.settings().0;
    if let Some(effort) = request.effort.as_deref() {
        params["effort"] = json!(effort);
    }
    if request.plan {
        params["collaborationMode"] = json!({
            "mode":"plan",
            "settings":{"model":model, "reasoning_effort":request.effort, "developer_instructions":null}
        });
    }
    let started = rpc.call("turn/start", params, None).await.map_err(Failure::Turn)?;
    effective.model = Some(model);
    // A thread setting does not identify the provider's serving tier.
    follow_turn(rpc, run, command.id, &thread_id, &started["turn"], effective, log).await
}

#[cfg(any(unix, windows))]
fn verify_thread(
    opened: &Value,
    resumed: Option<&str>,
    model: &str,
    service_tier: &str,
    cwd: &str,
    command: &AgentCommand,
    approval: &Value,
    target: Option<&Path>,
) -> Result<(), String> {
    if opened["model"] != model {
        return Err(format!("Codex did not confirm model {model}"));
    }
    if opened["serviceTier"] != service_tier {
        return Err(format!(
            "Codex did not acknowledge the requested service tier {service_tier}"
        ));
    }
    let roots = opened["runtimeWorkspaceRoots"].as_array();
    if opened["cwd"] != cwd
        || !roots.is_some_and(|roots| roots.as_slice() == [json!(cwd)])
        || resumed.is_some_and(|id| opened["thread"]["id"] != id)
    {
        return Err("Codex did not confirm the job's workspace or resumed thread".into());
    }
    let sandbox = &opened["sandbox"];
    let grant = command.grant.permissions;
    let sandbox_matches = match grant.mode {
        Mode::ReadOnly => sandbox["type"] == "readOnly",
        Mode::Writable => {
            sandbox["type"] == "workspaceWrite"
                && sandbox["excludeTmpdirEnvVar"] == true
                && sandbox["excludeSlashTmp"] == true
                && sandbox["writableRoots"]
                    .as_array()
                    .is_some_and(|roots| {
                        roots.iter().all(|root| root == cwd || target.is_some_and(|target| *root == json!(target)))
                            && target.is_none_or(|target| roots.contains(&json!(target)))
                    })
        }
    };
    if !sandbox_matches
        || sandbox["networkAccess"] != grant.allow_network
        || &opened["approvalPolicy"] != approval
        || opened["approvalsReviewer"] != "user"
    {
        return Err(
            "Codex did not confirm the requested native sandbox and approval policy".into(),
        );
    }
    Ok(())
}

#[cfg(any(unix, windows))]
struct PendingQuestion {
    native: Value,
    local: AgentInputId,
    sent: Option<AgentInputId>,
}

#[cfg(any(unix, windows))]
fn publish_rate_limits(
    rpc: &mut transport::Server, run: &AgentRun<'_>, command: AgentInputId,
) -> Result<(), Failure> {
    if let Some(limits) = rpc.take_rate_limits().filter(|_| run.provider() == ModelProvider::Openai) {
        run.rate_limits(command, limits).map_err(|error| Failure::Turn(error.to_string()))?;
    }
    Ok(())
}

#[cfg(any(unix, windows))]
async fn follow_turn(
    rpc: &mut transport::Server,
    run: &AgentRun<'_>,
    command: AgentInputId,
    thread: &str,
    started: &Value,
    effective: &mut EffectiveAgentSettings,
    log: &mut std::fs::File,
) -> Result<JobEnd, Failure> {
    use std::io::Write;
    use std::time::Duration;
    use tokio::time::{interval, Instant};
    let turn = started["id"]
        .as_str()
        .ok_or_else(|| Failure::Turn("Codex omitted the turn ID".into()))?;
    run.delivered(command).map_err(|e| Failure::Turn(e.to_string()))?;
    let terminal = matches!(started["status"].as_str(), Some("completed" | "interrupted" | "failed"));
    let mut questions: Vec<PendingQuestion> = Vec::new();
    let mut poll = interval(Duration::from_millis(40));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut interrupt_deadline = None;
    let mut steering = steering::Steering::new(run, thread, turn);
    let mut settle_deadline = None;
    loop {
        if let Some(deadline) = settle_deadline {
            if run.stop.reason().is_some() {
                return Err(Failure::Stopped);
            }
            if !steering.pending() {
                return Ok(JobEnd::Exit(0));
            }
            if Instant::now() >= deadline {
                return Err(steering.unconfirmed(run));
            }
        }
        // A question or completion can arrive before the turn/start reply.
        // Process those frames first, then keep live control and reads fair.
        let can_steer = !terminal && !rpc.has_queued_frames() && questions.is_empty()
            && interrupt_deadline.is_none() && settle_deadline.is_none()
            && steering.can_send() && run.stop.reason().is_none();
        let message = tokio::select! {
            message = rpc.next() => message.map_err(Failure::Turn)?,
            _ = steering.ready.notified(), if can_steer => {
                steering.send(rpc, run, command).await?;
                continue;
            }
            _ = poll.tick() => {
                if run.stop.reason().is_some() {
                    match interrupt_deadline {
                        None => {
                            rpc.send_interrupt(thread, turn).await.map_err(Failure::Turn)?;
                            interrupt_deadline = Some(Instant::now() + Duration::from_secs(2));
                        }
                        Some(deadline) if Instant::now() >= deadline => return Err(Failure::Stopped),
                        Some(_) => {}
                    }
                    continue;
                }
                for pending in questions.iter_mut().filter(|question| question.sent.is_none()) {
                    let answer = run.answer(pending.local).map_err(|e| Failure::Turn(e.to_string()))?;
                    if let Some((id, input)) = answer {
                        rpc.reply(&pending.native, native_answer(input)).await.map_err(Failure::Turn)?;
                        pending.sent = Some(id);
                    }
                }
                continue;
            }
        };
        publish_rate_limits(rpc, run, command)?;
        steering.observe(run, &message)?;
        let Some(method) = message["method"].as_str() else {
            continue;
        };
        let params = &message["params"];
        if params["threadId"] != thread {
            if let Some(id) = message.get("id") {
                rpc.reject(id, "request is outside the active Toryo thread")
                    .await
                    .map_err(Failure::Turn)?;
            }
            continue;
        }
        if method == "serverRequest/resolved" {
            if let Some(index) = questions
                .iter()
                .position(|question| question.native == params["requestId"])
            {
                let pending = questions.remove(index);
                run.resolve(pending.local, pending.sent)
                    .map_err(|e| Failure::Turn(e.to_string()))?;
            }
            continue;
        }
        if method == "turn/completed" && params["turn"]["id"] == turn {
            if interrupt_deadline.is_some() || run.stop.reason().is_some() {
                return Err(Failure::Stopped);
            }
            return match params["turn"]["status"].as_str() {
                Some("completed") if steering.pending() => {
                    // Completion can race the steer reply. Only an explicit
                    // rejection can safely fall back to another command.
                    settle_deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
                    continue;
                }
                Some("completed") => Ok(JobEnd::Exit(0)),
                Some("interrupted") => Err(Failure::Stopped),
                _ => Err(Failure::Turn(
                    params["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or("Codex ended the turn unsuccessfully")
                        .to_owned(),
                )),
            };
        }
        if params["turnId"] != turn && params["turn"]["id"] != turn {
            if let Some(id) = message.get("id") {
                rpc.reject(id, "request is outside the active Toryo turn")
                    .await
                    .map_err(Failure::Turn)?;
            }
            continue;
        }
        if let Some(id) = message.get("id") {
            let supported = match method {
                "item/tool/requestUserInput" => {
                    params["questions"].as_array().is_some_and(|questions| {
                        !questions.is_empty()
                            && questions.iter().all(|question| {
                                question["id"].is_string()
                                    && matches!(
                                        question.get("isSecret"),
                                        None | Some(Value::Bool(false))
                                    )
                            })
                    })
                }
                "item/commandExecution/requestApproval" => {
                    allows_command_approval(params, true) || allows_command_approval(params, false)
                }
                "item/fileChange/requestApproval" => true,
                _ => false,
            };
            if supported && interrupt_deadline.is_none() {
                let local = run
                    .question(command, method.into(), params.clone())
                    .map_err(|e| Failure::Turn(e.to_string()))?;
                questions.push(PendingQuestion {
                    native: id.clone(),
                    local,
                    sent: None,
                });
            } else {
                let reason = "Toryo cannot answer this native Codex request";
                rpc.reject(id, reason).await.map_err(Failure::Turn)?;
                run.native(AgentEvent::Native {
                    command,
                    method: method.into(),
                    details: json!({"reason":reason}),
                })
                .map_err(|e| Failure::Turn(e.to_string()))?;
            }
            continue;
        }
        if matches!(
            method,
            "item/agentMessage/delta"
                | "item/commandExecution/outputDelta"
                | "item/started"
                | "item/completed"
                | "turn/started"
                | "turn/diff/updated"
                | "turn/plan/updated"
                | "error"
                | "model/rerouted"
        ) {
            // Deltas are retained only in the expiring activity journal.
            if method != "item/commandExecution/outputDelta" {
                let mut line = serde_json::to_vec(&message).map_err(|e| Failure::Turn(e.to_string()))?;
                line.push(b'\n');
                log.write_all(&line).map_err(|e| Failure::Turn(e.to_string()))?;
            }
            run.native(AgentEvent::Native {
                command,
                method: method.into(),
                details: params.clone(),
            })
            .map_err(|e| Failure::Turn(e.to_string()))?;
            // The MCP listener shares this thread with the provider stream.
            tokio::task::yield_now().await;
        }
        if method == "model/rerouted" {
            effective.model = params["toModel"].as_str().map(str::to_owned);
            effective.fast = None;
            rpc.send_interrupt(thread, turn)
                .await
                .map_err(Failure::Turn)?;
            return Err(Failure::Turn("Codex rerouted the requested model".into()));
        }
    }
}

// A missing decision list lets the client use the protocol's default choices.
pub(super) fn allows_command_approval(params: &serde_json::Value, approve: bool) -> bool {
    let decisions = &params["availableDecisions"];
    decisions.is_null()
        || decisions.as_array().is_some_and(|decisions| {
            decisions
                .iter()
                .any(|decision| decision == approval_decision(approve))
        })
}

fn approval_decision(approve: bool) -> &'static str {
    if approve {
        "accept"
    } else {
        "decline"
    }
}

#[cfg(any(unix, windows))]
fn native_answer(input: AgentInput) -> Value {
    match input {
        AgentInput::Answer { answers, .. } => {
            let answers: serde_json::Map<_, _> = answers
                .into_iter()
                .map(|(id, values)| (id, json!({"answers":values})))
                .collect();
            json!({"answers":answers})
        }
        AgentInput::Approval { approve, .. } => {
            json!({"decision":approval_decision(approve)})
        }
        AgentInput::Instruction { .. } | AgentInput::Steer { .. } => unreachable!("question response"),
    }
}
