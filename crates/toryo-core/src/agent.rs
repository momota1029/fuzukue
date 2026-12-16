//! Durable agent jobs and native runtime adapters.

mod claude;
mod codex;
mod common;
mod history;
mod input;
mod model;
mod session;

pub use claude::{ClaudeAdapter, ClaudeLaunch, ClaudePermissionMode, ClaudeStreamDecoder, ClaudeStreamEvent};
#[cfg(any(unix, windows))]
pub use claude::ClaudeProcess;
pub use codex::CodexAdapter;
pub use common::{CommonAgentEvent, CommonAgentProgress};
#[cfg(any(unix, windows))]
pub use codex::CodexTransport;
pub use model::{
    agent_capabilities, AgentCapabilities, AgentModel, AgentModels, AgentRuntime, CapabilityStatus,
    ModelProvider,
};

pub use session::AgentSubscription;

use crate::store::{JobEntry, Operation, State};
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAdapter {
    Codex,
    Claude,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub workspace: WorkspaceId,
    pub snapshot: SnapshotId,
    pub adapter: AgentAdapter,
    pub model: String,
    pub instruction: String,
    /// An explicit Git commit subject and optional body for this job's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_message: Option<String>,
    /// The title of a TODO this job is expected to close.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::AgentAttachment>,
    /// Trusted host instructions for this job, applied as Codex developer instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The allowed tools for the job-scoped MCP server. Connection details are transient.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tools: Option<Vec<String>>,
    /// Tools explicitly authorized for automatic MCP approval by the embedding host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_auto_approve: Vec<String>,
    /// Use Codex plan collaboration mode with read-only permissions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    /// Native approval policy. An omitted policy keeps the adapter default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_approval: Option<CodexApproval>,
    /// Forward Claude Code's native permission and question requests to the caller.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_prompts: bool,
    /// Use Claude Code's manual permission mode when the job grant is writable.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_manual: bool,
    #[serde(default)]
    pub fast: bool,
    pub permissions: AgentPermissions,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodexApproval {
    Untrusted,
    OnRequest,
    ElicitationOnly,
}

impl CodexApproval {
    pub fn native_policy(self) -> serde_json::Value {
        use serde_json::json;
        match self {
            Self::Untrusted => json!("untrusted"),
            Self::OnRequest => json!("on-request"),
            // The native "never" policy would also suppress MCP elicitations.
            Self::ElicitationOnly => json!({"granular": {
                "mcp_elicitations": true, "rules": false, "sandbox_approval": false,
                "request_permissions": false, "skill_approval": false,
            }}),
        }
    }
}

/// A transient connection to the host's scoped MCP server. Never persist this value.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentMcpConnection {
    pub url: String,
    pub bearer: String,
}

impl std::fmt::Debug for AgentMcpConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AgentMcpConnection([redacted])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentPermissions {
    pub mode: Mode,
    #[serde(default)]
    pub allow_network: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentPermissionRevision {
    pub revision: u64,
    pub permissions: AgentPermissions,
}

/// IDs are scoped to the job, including the IDs of inputs accepted for a question.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct AgentInputId(pub u64);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentInput {
    Instruction {
        text: String,
    },
    /// Prefer the current turn, falling back to the normal command queue.
    Steer {
        text: String,
    },
    Answer {
        question: AgentInputId,
        answers: BTreeMap<String, Vec<String>>,
    },
    Approval {
        question: AgentInputId,
        approve: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentInputReceipt {
    pub job: JobId,
    pub input: AgentInputId,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentQuestion {
    pub id: AgentInputId,
    pub command: AgentInputId,
    pub method: String,
    pub details: serde_json::Value,
}

impl AgentQuestion {
    fn validate(&self, input: &AgentInput) -> Result<(), Error> {
        match (self.method.as_str(), input) {
            ("item/tool/requestUserInput" | "claude/requestUserInput", AgentInput::Answer { answers, .. }) => {
                let questions = self.details["questions"]
                    .as_array()
                    .ok_or(Error::InvalidInput)?;
                if answers.len() != questions.len()
                    || !questions.iter().all(|question| {
                        question["id"]
                            .as_str()
                            .and_then(|id| answers.get(id))
                            .is_some_and(|values| !values.is_empty())
                    })
                {
                    return Err(Error::InvalidInput);
                }
            }
            ("item/commandExecution/requestApproval", AgentInput::Approval { approve, .. })
                if codex::allows_command_approval(&self.details, *approve) => {}
            ("item/fileChange/requestApproval" | "claude/requestApproval", AgentInput::Approval { .. }) => {}
            _ => return Err(Error::InvalidInput),
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum InputDelivery {
    Accepted,
    Delivered,
    Undelivered { reason: String },
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EffectiveAgentSettings {
    /// The model confirmed by the native harness, when available.
    pub model: Option<String>,
    /// The provider's confirmed Fast status, when available.
    pub fast: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentCommandResult {
    pub command: AgentInputId,
    pub permissions: AgentPermissionRevision,
    pub effective: EffectiveAgentSettings,
    pub end: JobEnd,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    State {
        state: JobState,
        slot: Option<SlotRef>,
    },
    Input {
        input: AgentInputId,
        delivery: InputDelivery,
    },
    PermissionChanged {
        permissions: AgentPermissionRevision,
    },
    CommandStarted {
        command: AgentInputId,
        permissions: AgentPermissionRevision,
    },
    Question {
        question: AgentQuestion,
    },
    QuestionClosed {
        question: AgentInputId,
        reason: Option<String>,
    },
    Native {
        command: AgentInputId,
        method: String,
        details: serde_json::Value,
    },
    CommandCompleted {
        result: AgentCommandResult,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentProgress {
    pub cursor: EventCursor,
    pub event: AgentEvent,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentStatus {
    pub job: Job,
    pub cursor: EventCursor,
    pub permissions: AgentPermissionRevision,
    pub running_command: Option<AgentInputId>,
    pub running_permissions: Option<AgentPermissionRevision>,
    pub questions: Vec<AgentQuestion>,
    pub inputs: BTreeMap<AgentInputId, InputDelivery>,
    /// Current durable reports for this job attempt.
    #[serde(default, skip_serializing_if = "WorkerReports::is_empty")]
    pub worker_reports: WorkerReports,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentResult {
    pub job: JobResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<AgentOutcome>,
    /// The accepted request, including its requested speed for every command.
    pub requested: AgentRequest,
    pub commands: Vec<AgentCommandResult>,
    /// Actual outcome from the job's configured test endpoint.
    #[serde(default)]
    pub configured_test: Option<Box<BuildReport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_bundle: Option<ResultBundle>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOutcome {
    Changed,
    NoChange,
    Blocked,
}

impl AgentOutcome {
    fn from_job(result: &JobResult) -> Self {
        match (result.end, result.changed, &result.output) {
            (JobEnd::Exit(0), Some(true), SavedOutput::Snapshot { .. }) => Self::Changed,
            (JobEnd::Exit(0), Some(false), _) | (JobEnd::Exit(0), None, SavedOutput::None) => {
                Self::NoChange
            }
            _ => Self::Blocked,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct AgentEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) directory_job: Option<DirectoryJobPolicy>,
    /// A queued job needs a fresh server check after a Toryo restart.
    #[serde(skip)]
    pub(crate) directory_ready: bool,
    /// Position of the terminal checkpoint, independent of slot and polling order.
    #[serde(default)]
    pub(crate) completion_order: u64,
    #[serde(default)]
    pub(crate) shared_test: Option<TestSpec>,
    #[serde(default)]
    configured_test: Option<Box<BuildReport>>,
    pub(crate) request: AgentRequest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) selection: Option<AgentModel>,
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) codex_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) claude_session_id: Option<String>,
    permissions: AgentPermissionRevision,
    sequence: u64,
    inputs: BTreeMap<AgentInputId, (AgentInput, InputDelivery)>,
    /// Wake only this job's current turn. The durable queue is authoritative.
    #[serde(skip)]
    steer_ready: Arc<tokio::sync::Notify>,
    pub(crate) questions: BTreeMap<AgentInputId, AgentQuestion>,
    pub(crate) events: history::History,
    last_state: Option<(JobState, Option<SlotRef>)>,
    pub(crate) active: Option<(AgentInputId, AgentPermissionRevision)>,
    commands: Vec<AgentCommandResult>,
    finishing: bool,
}

impl AgentEntry {
    pub(crate) fn test_network(&self) -> bool {
        self.permissions.permissions.allow_network
    }

    pub(crate) fn new(request: AgentRequest, model: String) -> Self {
        let mut entry = Self {
            permissions: AgentPermissionRevision {
                revision: 1,
                permissions: request.permissions,
            },
            request,
            directory_job: None,
            directory_ready: false,
            selection: None,
            model,
            codex_thread_id: None,
            claude_session_id: None,
            shared_test: None,
            completion_order: 0,
            configured_test: None,
            sequence: 0,
            inputs: BTreeMap::new(),
            steer_ready: Arc::default(),
            questions: BTreeMap::new(),
            events: vec![AgentEvent::State {
                state: JobState::Queued,
                slot: None,
            }].into(),
            last_state: Some((JobState::Queued, None)),
            active: None,
            commands: Vec::new(),
            finishing: false,
        };
        entry.accept(AgentInput::Instruction {
            text: entry.request.instruction.clone(),
        });
        entry
    }

    fn allocate(&mut self) -> AgentInputId {
        self.sequence += 1;
        AgentInputId(self.sequence)
    }

    fn accept(&mut self, input: AgentInput) -> AgentInputId {
        let id = self.allocate();
        self.inputs.insert(id, (input, InputDelivery::Accepted));
        self.events.push(AgentEvent::Input {
            input: id,
            delivery: InputDelivery::Accepted,
        });
        id
    }

    fn delivery(&mut self, input: AgentInputId, delivery: InputDelivery) {
        self.inputs.get_mut(&input).expect("accepted input").1 = delivery.clone();
        self.events.push(AgentEvent::Input { input, delivery });
    }

    pub(crate) fn record_state(&mut self, job: &Job) {
        let step = (job.state, job.slot.clone());
        if self.last_state.as_ref() != Some(&step) {
            self.last_state = Some(step.clone());
            self.events.push(AgentEvent::State {
                state: step.0,
                slot: step.1,
            });
        }
    }

    pub(crate) fn finish(&mut self, end: JobEnd) {
        self.directory_job = None;
        let reason = format!("job ended with {end:?}");
        if let Some((command, permissions)) = self.active.take() {
            self.complete(AgentCommandResult {
                command,
                permissions,
                effective: EffectiveAgentSettings::default(),
                end,
                reason: Some(reason.clone()),
            });
        }
        let pending: Vec<_> = self
            .inputs
            .iter()
            .filter_map(|(id, (_, delivery))| (*delivery == InputDelivery::Accepted).then_some(*id))
            .collect();
        for id in pending {
            self.delivery(
                id,
                InputDelivery::Undelivered {
                    reason: reason.clone(),
                },
            );
        }
        self.close_questions(&reason);
        self.finishing = true;
    }

    fn close_questions(&mut self, reason: &str) {
        for (id, _) in std::mem::take(&mut self.questions) {
            self.events.push(AgentEvent::QuestionClosed {
                question: id,
                reason: Some(reason.into()),
            });
            if let Some(input) = self.answer_for(id) {
                self.delivery(
                    input,
                    InputDelivery::Undelivered {
                        reason: reason.into(),
                    },
                );
            }
        }
    }

    fn complete(&mut self, result: AgentCommandResult) {
        self.active = None;
        self.events.push(AgentEvent::CommandCompleted {
            result: result.clone(),
        });
        self.commands.push(result);
    }

    fn answer_for(&self, question: AgentInputId) -> Option<AgentInputId> {
        self.inputs
            .iter()
            .find_map(|(id, (input, status))| match input {
                AgentInput::Answer {
                    question: target, ..
                }
                | AgentInput::Approval {
                    question: target, ..
                } if *target == question && *status == InputDelivery::Accepted => Some(*id),
                _ => None,
            })
    }

    fn next_instruction(&self) -> Option<(AgentInputId, &str)> {
        self.inputs
            .iter()
            .find_map(|(id, (input, status))| match input {
                AgentInput::Instruction { text } | AgentInput::Steer { text }
                    if *status == InputDelivery::Accepted => {
                    Some((*id, text.as_str()))
                }
                _ => None,
            })
    }

    pub(crate) fn model_selection(&self) -> AgentModel {
        self.selection.clone().unwrap_or_else(|| AgentModel {
            runtime: match self.request.adapter {
                AgentAdapter::Codex => AgentRuntime::Codex,
                AgentAdapter::Claude => AgentRuntime::ClaudeCode,
            },
            provider: match self.request.adapter {
                AgentAdapter::Codex => ModelProvider::Openai,
                AgentAdapter::Claude => ModelProvider::Anthropic,
            },
            model: self.request.model.clone(),
        })
    }

    pub(crate) fn mode(&self) -> Mode {
        self.permissions.permissions.mode
    }

    pub(crate) fn end(&self) -> Option<JobEnd> {
        self.commands.last().map(|command| command.end)
    }

    fn cursor(&self) -> EventCursor {
        EventCursor(self.events.len() as u64)
    }
}

fn agent(entry: &JobEntry) -> Result<&AgentEntry, Error> {
    entry.agent.as_ref().ok_or(Error::NotFound)
}

fn allowed(workspace: &Workspace, permissions: AgentPermissions) -> Result<(), Error> {
    if permissions.allow_network && permissions.mode == Mode::ReadOnly {
        return Err(Error::AgentSettings(
            "Codex read-only mode does not support this network grant".into(),
        ));
    }
    if permissions.allow_network && !workspace.settings.allow_network {
        return Err(Error::AgentSettings(
            "the workspace has not enabled network access".into(),
        ));
    }
    Ok(())
}

fn validate_mcp(tools: Option<&[String]>, connection: Option<&AgentMcpConnection>) -> Result<(), Error> {
    match (tools, connection) {
        (None, None) => Ok(()),
        (Some(tools), Some(connection)) => {
            let unique: std::collections::BTreeSet<_> = tools.iter().collect();
            if tools.is_empty() || unique.len() != tools.len() || tools.iter().any(|name|
                name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
                || connection.bearer.is_empty()
                || connection.bearer.bytes().any(|c| c.is_ascii_control())
            {
                return Err(Error::InvalidInput);
            }
            let url = url::Url::parse(&connection.url).map_err(|_| Error::InvalidInput)?;
            let loopback = url.host_str().and_then(|host| host.parse::<std::net::IpAddr>().ok())
                .is_some_and(|ip| ip.is_loopback());
            if url.scheme() != "http" || !loopback || !url.username().is_empty()
                || url.password().is_some() || url.fragment().is_some()
            {
                return Err(Error::InvalidInput);
            }
            Ok(())
        }
        _ => Err(Error::InvalidInput),
    }
}

impl ToryoCore {
    /// Check Codex catalog settings without accepting or launching an agent job.
    pub fn check_codex_settings(&self, model: String, effort: Option<String>, fast: bool) -> Result<String, Error> {
        let input = AgentRequest {
            workspace: WorkspaceId(String::new()), snapshot: SnapshotId(String::new()),
            adapter: AgentAdapter::Codex, model, instruction: String::new(),
            commit_message: None, todo_title: None, attachments: Vec::new(),
            developer_instructions: None, effort, mcp_tools: None, mcp_auto_approve: Vec::new(),
            plan: false, codex_approval: None, claude_prompts: false, claude_manual: false, fast,
            permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
        };
        if input.model.trim().is_empty() { return Err(Error::InvalidInput); }
        self.inner.codex.validate(&self.inner.store.root, &input, ModelProvider::Openai)
    }

    /// Accept an agent job on a pinned workspace version. The actor comes from the
    /// embedding host's authenticated user session.
    pub fn submit_agent(
        &self,
        actor: &ActorId,
        request: &RequestId,
        input: AgentRequest,
    ) -> Result<Receipt<Job>, Error> {
        self.submit_agent_scoped(actor, request, input, None)
    }

    /// Submit with transient MCP connection details; the connection is never journaled.
    pub fn submit_agent_scoped(
        &self,
        actor: &ActorId,
        request: &RequestId,
        input: AgentRequest,
        connection: Option<AgentMcpConnection>,
    ) -> Result<Receipt<Job>, Error> {
        self.submit_agent_with_skills(actor, request, input, SkillSnapshot::default(), connection)
    }

    /// Submit with an explicit, content-pinned skill selection and optional transient MCP.
    pub fn submit_agent_with_skills(
        &self,
        actor: &ActorId,
        request: &RequestId,
        input: AgentRequest,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    ) -> Result<Receipt<Job>, Error> {
        self.submit_configured_agent(actor, request, input, skills, connection, None, None, None, None)
    }

    /// Replace the embedding host's named model configuration.
    pub fn configure_agent_models(&self, models: AgentModels) -> Result<(), Error> {
        models.validate()?;
        self.inner.lock()?.agent_models = models;
        Ok(())
    }

    /// Resolve a configured name once and persist its resulting model choice.
    pub fn submit_named_agent(
        &self,
        actor: &ActorId,
        request: &RequestId,
        input: AgentRequest,
        name: &str,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    ) -> Result<Receipt<Job>, Error> {
        let selection = self.inner.lock()?.agent_models.resolve(name)?;
        self.submit_agent_model(actor, request, input, selection, skills, connection)
    }

    /// Submit a job with an explicit runtime, provider and model.
    pub fn submit_agent_model(
        &self,
        actor: &ActorId,
        request: &RequestId,
        mut input: AgentRequest,
        mut selection: AgentModel,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    ) -> Result<Receipt<Job>, Error> {
        selection.validate()?;
        selection.model = selection.model.trim().to_owned();
        if agent_capabilities(selection.runtime, selection.provider).availability
            != CapabilityStatus::Available
        {
            return Err(Error::AgentSettings("runtime/provider is not implemented".into()));
        }
        input.adapter = match selection.runtime {
            AgentRuntime::Codex => AgentAdapter::Codex,
            AgentRuntime::ClaudeCode => AgentAdapter::Claude,
        };
        input.model = selection.model.clone();
        self.submit_configured_agent(
            actor, request, input, skills, connection, None, None, Some(selection), None,
        )
    }

    pub(crate) fn submit_configured_agent(
        &self,
        actor: &ActorId,
        request: &RequestId,
        mut input: AgentRequest,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
        test: Option<TestSpec>,
        repair: Option<(&str, &CommitId)>,
        selection: Option<AgentModel>,
        directory_job: Option<DirectoryJobPolicy>,
    ) -> Result<Receipt<Job>, Error> {
        if let Some(scope) = &directory_job {
            if test.is_some() || request != &scope.request || input.permissions.mode != Mode::Writable
                || input.permissions.allow_network || input.workspace != scope.policy.workspace
            {
                return Err(Error::InvalidInput);
            }
        }
        if let Some(test) = &test {
            test.validate()?;
            if input.mcp_tools.is_some() || connection.is_some() {
                return Err(Error::InvalidInput);
            }
        }
        validate_mcp(input.mcp_tools.as_deref(), connection.as_ref())?;
        let approved: std::collections::BTreeSet<_> = input.mcp_auto_approve.iter().collect();
        if approved.len() != input.mcp_auto_approve.len()
            || input.mcp_auto_approve.iter().any(|name| !input.mcp_tools.as_ref().is_some_and(|tools| tools.contains(name)))
        {
            return Err(Error::InvalidInput);
        }
        input.model = input.model.trim().to_owned();
        let operation = if let Some(selection) = &selection {
            Operation::SubmitAgentModel(input.clone(), selection.clone(), skills.clone())
        } else if let Some((id, commit)) = repair {
            Operation::Repair(id.to_owned(), commit.clone())
        } else if let Some(test) = &test {
            if skills.skills().is_empty() {
                Operation::Develop(input.clone(), test.clone())
            } else {
                Operation::DevelopWithSkills(input.clone(), test.clone(), skills.clone())
            }
        } else if skills.skills().is_empty() {
            Operation::SubmitAgent(input.clone())
        } else {
            Operation::SubmitAgentWithSkills(input.clone(), skills.clone())
        };
        {
            let runtime = self.inner.lock()?;
            runtime.state.workspace(actor, &input.workspace)?;
            if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
                let receipt = submission_job(receipt)?;
                if runtime.agent_mcp.get(&receipt.accepted.id).is_some_and(|current| Some(current) != connection.as_ref()) {
                    return Err(Error::RequestConflict);
                }
                crate::attachments::release(&self.inner.store.root, &input.attachments);
                return Ok(receipt);
            }
        }
        if input.model.is_empty() || input.instruction.trim().is_empty()
            || input.plan && (input.permissions.mode != Mode::ReadOnly || input.permissions.allow_network) {
            return Err(Error::InvalidInput);
        }
        // Catalog lookup runs outside the core lock. A concurrent submission can
        // commit during lookup, so the receipt and workspace are checked again.
        let model = match input.adapter {
            AgentAdapter::Codex => {
                let provider = selection.as_ref().map_or(ModelProvider::Openai, |choice| choice.provider);
                self.inner.codex.validate(&self.inner.store.root, &input, provider)?
            }
            AgentAdapter::Claude => self.inner.claude.validate(&input)?,
        };
        let mut runtime = self.inner.lock()?;
        let workspace = runtime.state.workspace(actor, &input.workspace)?;
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            let receipt = submission_job(receipt)?;
            if runtime.agent_mcp.get(&receipt.accepted.id).is_some_and(|current| Some(current) != connection.as_ref()) {
                return Err(Error::RequestConflict);
            }
            crate::attachments::release(&self.inner.store.root, &input.attachments);
            return Ok(receipt);
        }
        if runtime.shutting_down {
            return Err(Error::Unavailable);
        }
        match workspace.workspace.state {
            WorkspaceState::Open => {}
            WorkspaceState::Closed if directory_job.is_some() => {}
            WorkspaceState::RecoveryRequired => return Err(Error::RecoveryRequired),
            _ => return Err(Error::WorkspaceClosed),
        }
        allowed(&workspace.workspace, input.permissions)?;
        if !self.inner.backend.separate_working_tree() {
            let runtime = match input.adapter {
                AgentAdapter::Codex => "Codex",
                AgentAdapter::Claude => "Claude Code",
            };
            return Err(Error::AgentSettings(format!("{runtime} jobs require a separate working tree")));
        }
        self.inner.agent_execution(workspace, input.adapter, input.permissions.mode, directory_job.as_ref())?;
        let (staging, directory, version) = if let Some((id, commit)) = repair {
            let item = runtime.state.queue.get(id).ok_or(Error::NotFound)?;
            if item.workspace != input.workspace
                || !item.can_repair()
                || item.attempts.last().map(|t| &t.git.commit) != Some(commit)
            {
                return Err(Error::StaleVersion);
            }
            let staging = self.inner.store.new_job()?;
            let excluded_inputs = queue::materialize(workspace, commit, &staging.path().join("input"))?;
            let version = Version {
                id: input.snapshot.clone(),
                ws: input.workspace.clone(),
                document_limits: None,
                source: Source::IntegrationTrial(id.to_owned()),
                excluded_inputs,
                base_commit: Some(commit.clone()),
                expires_at: expires(self.inner.retention.versions),
            };
            self.inner.finish_pin(staging, version)?
        } else {
            self.inner.pin_input(&runtime.state, workspace, &input.snapshot, Path::new("."))?
        };
        crate::attachments::pin(&self.inner.store.root, staging.path(), &input.attachments)?;
        let staged_attachments = input.attachments.clone();
        let mut state = runtime.state.clone();
        let job = Job {
            id: JobId(state.allocate("agent")),
            ws: input.workspace.clone(),
            actor: actor.clone(),
            input: version,
            placement: Placement::Auto,
            slot: None,
            state: JobState::Queued,
        };
        let job_id = job.id.clone();
        if let Some((id, _)) = repair {
            let item = state.queue.get_mut(id).expect("validated queue item");
            item.repair_job = Some(job_id.clone());
            item.status = QueueStatus::Repairing;
            item.message.clear();
        }
        state.jobs.insert(
            job.id.clone(),
            JobEntry {
                job: job.clone(),
                // Stored command fields support old command journals and common slot
                // recovery. Native execution is dispatched from the agent record.
                command: Command {
                    argv: Vec::new(),
                    cwd: ".".into(),
                    mode: input.permissions.mode,
                    placement: Placement::Auto,
                    timeout: 0,
                },
                skills,
                mcp: Default::default(),
                agent: Some(AgentEntry { directory_job, shared_test: test, selection, ..AgentEntry::new(input, model) }),
                directory,
                input_policy: git::INPUT_POLICY,
                runner: None,
                boot_id: None,
                policy: None,
                result: None,
                work_activity_expires_at: None,
                work_activity_output_purged: false,
                worker_reports: Default::default(),
                progress: Vec::new(),
            },
        );
        let receipt = accept(
            &self.inner,
            &mut runtime,
            state,
            actor,
            request,
            operation,
            Accepted::Submit(job),
        )?;
        let _ = staging.keep();
        crate::attachments::release(&self.inner.store.root, &staged_attachments);
        if let Some(connection) = connection {
            runtime.agent_mcp.insert(job_id, connection);
        }
        self.inner.schedule_dispatch();
        Ok(receipt.job())
    }

    /// The server checkpoints the accepted job ID and checks permission again
    /// after catalog lookup and input pinning, before allowing dispatch.
    pub(crate) fn start_directory_job(
        &self, actor: &ActorId, job: &JobId, scope: &DirectoryJobPolicy,
    ) -> Result<(), Error> {
        {
            let runtime = self.inner.lock()?;
            let entry = runtime.state.job(actor, job)?;
            if entry.job.state != JobState::Queued {
                return Ok(());
            }
            if agent(entry)?.directory_job.as_ref() != Some(scope) {
                return Err(Error::RequestConflict);
            }
        }
        self.open_job_directory(actor, &scope.policy.workspace, Some(scope))?;
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        if entry.job.state == JobState::Queued {
            let workspace = runtime.state.workspace(actor, &entry.job.ws)?;
            self.inner.validate_directory_job(workspace, Mode::Writable, scope)?;
            agent_mut(&mut runtime.state, job).directory_ready = true;
            self.inner.schedule_dispatch();
        }
        Ok(())
    }

    /// Look up the original scoped submission without its transient MCP credentials.
    /// When cancelling, fence a missing submission against any in-flight retry.
    pub fn reconcile_agent_submission(
        &self,
        actor: &ActorId,
        request: &RequestId,
        input: AgentRequest,
        cancel_pending: bool,
    ) -> Result<Option<Receipt<Job>>, Error> {
        self.reconcile_configured_submission(actor, request, input, None, cancel_pending)
    }

    pub(crate) fn reconcile_configured_submission(
        &self,
        actor: &ActorId,
        request: &RequestId,
        mut input: AgentRequest,
        development: Option<(TestSpec, SkillSnapshot)>,
        cancel_pending: bool,
    ) -> Result<Option<Receipt<Job>>, Error> {
        input.model = input.model.trim().to_owned();
        let mut runtime = self.inner.lock()?;
        let workspace = input.workspace.clone();
        let operation = match development {
            Some((test, skills)) => {
                test.validate()?;
                if skills.skills().is_empty() {
                    Operation::Develop(input, test)
                } else {
                    Operation::DevelopWithSkills(input, test, skills)
                }
            }
            None => Operation::SubmitAgent(input),
        };
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return match receipt.accepted {
                Accepted::AgentSubmissionCancelled => Ok(None),
                _ => submission_job(receipt).map(Some),
            };
        }
        if cancel_pending {
            runtime.state.workspace(actor, &workspace)?;
            let state = runtime.state.clone();
            accept(&self.inner, &mut runtime, state, actor, request, operation,
                Accepted::AgentSubmissionCancelled)?;
        }
        Ok(None)
    }

    /// Accept a follow-up instruction, question answer, or native approval response.
    pub fn send_agent_input(
        &self,
        actor: &ActorId,
        request: &RequestId,
        job: &JobId,
        input: AgentInput,
    ) -> Result<Receipt<AgentInputReceipt>, Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let current = agent(entry)?;
        let operation = Operation::AgentInput(job.clone(), input.clone());
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(input_receipt(receipt));
        }
        if runtime.shutting_down || entry.job.state == JobState::Cancelling || current.finishing {
            return Err(Error::AgentInputClosed);
        }
        match &input {
            AgentInput::Instruction { text } | AgentInput::Steer { text } if text.trim().is_empty() => {
                return Err(Error::InvalidInput)
            }
            AgentInput::Answer { question, .. } | AgentInput::Approval { question, .. } => {
                let target = current
                    .questions
                    .get(question)
                    .ok_or(Error::AgentQuestionClosed)?;
                if current.answer_for(*question).is_some() {
                    return Err(Error::AgentQuestionClosed);
                }
                target.validate(&input)?;
                if matches!(input, AgentInput::Approval { approve: true, .. })
                    && current
                        .active
                        .is_some_and(|(_, grant)| grant.permissions.mode == Mode::ReadOnly)
                {
                    return Err(Error::Forbidden);
                }
            }
            _ => {}
        }
        let wake = matches!(input, AgentInput::Steer { .. }).then(|| current.steer_ready.clone());
        let mut state = runtime.state.clone();
        let id = agent_mut(&mut state, job).accept(input);
        let accepted = Accepted::AgentInput(AgentInputReceipt {
            job: job.clone(),
            input: id,
        });
        let receipt = accept(
            &self.inner,
            &mut runtime,
            state,
            actor,
            request,
            operation,
            accepted,
        )?;
        if let Some(wake) = wake {
            wake.notify_one();
        }
        Ok(input_receipt(receipt))
    }

    /// Change permissions from the host's authenticated user side. The running
    /// command continues with its captured revision.
    pub fn set_agent_permissions(
        &self,
        actor: &ActorId,
        request: &RequestId,
        job: &JobId,
        permissions: AgentPermissions,
    ) -> Result<Receipt<AgentPermissionRevision>, Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let current = agent(entry)?;
        let workspace = runtime.state.workspace(actor, &entry.job.ws)?;
        let operation = Operation::AgentPermissions(job.clone(), permissions);
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(permission_receipt(receipt));
        }
        if runtime.shutting_down || entry.job.state == JobState::Cancelling || current.finishing {
            return Err(Error::AgentInputClosed);
        }
        allowed(&workspace.workspace, permissions)?;
        if current.request.plan && (permissions.mode != Mode::ReadOnly || permissions.allow_network) {
            return Err(Error::InvalidInput);
        }
        self.inner.agent_execution(workspace, current.request.adapter, permissions.mode, current.directory_job.as_ref())?;
        let updated = AgentPermissionRevision {
            revision: current.permissions.revision + 1,
            permissions,
        };
        let mut state = runtime.state.clone();
        let saved = agent_mut(&mut state, job);
        saved.permissions = updated;
        saved.events.push(AgentEvent::PermissionChanged {
            permissions: updated,
        });
        accept(
            &self.inner,
            &mut runtime,
            state,
            actor,
            request,
            operation,
            Accepted::AgentPermissions(updated),
        )
        .map(permission_receipt)
    }

    pub fn agent_status(&self, actor: &ActorId, job: &JobId) -> Result<AgentStatus, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let saved = agent(entry)?;
        Ok(AgentStatus {
            job: entry.job.clone(),
            cursor: saved.cursor(),
            permissions: saved.permissions,
            running_command: saved.active.map(|(command, _)| command),
            running_permissions: saved.active.map(|(_, permissions)| permissions),
            questions: saved.questions.values().cloned().collect(),
            worker_reports: entry.worker_reports(),
            inputs: saved
                .inputs
                .iter()
                .map(|(id, (_, delivery))| (*id, delivery.clone()))
                .collect(),
        })
    }

    /// Return the model selection pinned when this job was accepted.
    pub fn agent_model(&self, actor: &ActorId, job: &JobId) -> Result<AgentModel, Error> {
        let runtime = self.inner.lock()?;
        let saved = agent(runtime.state.job(actor, job)?)?;
        Ok(saved.model_selection())
    }

    pub fn agent_result(&self, actor: &ActorId, job: &JobId) -> Result<AgentResult, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let saved = agent(entry)?;
        let result = entry.result.as_ref().ok_or(Error::Pending)?;
        if result.expires_at.0 <= now().0 {
            return Err(Error::ResultExpired);
        }
        Ok(AgentResult {
            job: JobResult {
                worker_reports: entry.worker_reports(),
                ..result.clone()
            },
            outcome: Some(AgentOutcome::from_job(result)),
            requested: saved.request.clone(),
            commands: saved.commands.clone(),
            configured_test: saved.configured_test.clone(),
            result_bundle: runtime.state.integrations.values().find(|item| item.job == *job)
                .and_then(|item| item.report.bundle.clone()),
        })
    }
}

impl Inner {
    pub(crate) fn record_configured_test(&self, job: &JobId, report: Option<BuildReport>) -> Result<(), Error> {
        let mut runtime = self.lock()?;
        let mut state = runtime.state.clone();
        agent_mut(&mut state, job).configured_test = report.map(Box::new);
        self.commit(&mut runtime, state)
    }
}

fn accept(
    inner: &Inner,
    runtime: &mut Runtime,
    mut state: State,
    actor: &ActorId,
    request: &RequestId,
    operation: Operation,
    accepted: Accepted,
) -> Result<Receipt<Accepted>, Error> {
    let receipt = state.accept(
        actor,
        request,
        operation,
        accepted,
        RequestState::Completed,
        expires(inner.retention.requests),
    );
    inner.commit(runtime, state)?;
    Ok(receipt)
}

fn submission_job(receipt: Receipt<Accepted>) -> Result<Receipt<Job>, Error> {
    match receipt.accepted {
        Accepted::Submit(_) => Ok(receipt.job()),
        Accepted::AgentSubmissionCancelled => Err(Error::AgentInputClosed),
        _ => Err(Error::RequestConflict),
    }
}

fn input_receipt(receipt: Receipt<Accepted>) -> Receipt<AgentInputReceipt> {
    receipt.map(|value| match value {
        Accepted::AgentInput(input) => input,
        _ => unreachable!("agent input receipt"),
    })
}

fn permission_receipt(receipt: Receipt<Accepted>) -> Receipt<AgentPermissionRevision> {
    receipt.map(|value| match value {
        Accepted::AgentPermissions(permissions) => permissions,
        _ => unreachable!("agent permission receipt"),
    })
}

fn agent_mut<'a>(state: &'a mut State, job: &JobId) -> &'a mut AgentEntry {
    state
        .jobs
        .get_mut(job)
        .and_then(|entry| entry.agent.as_mut())
        .expect("running agent job")
}

pub(crate) struct AgentRun<'a> {
    pub(crate) inner: &'a Arc<Inner>,
    pub(crate) entry: &'a JobEntry,
    pub(crate) stop: &'a StopToken,
    pub(crate) investigation: Option<&'a str>,
    pub(crate) conversation: Option<&'a crate::interrupted::Conversation>,
}

pub(crate) struct AgentCommand {
    pub(crate) id: AgentInputId,
    pub(crate) text: String,
    pub(crate) grant: AgentPermissionRevision,
    pub(crate) denied: Option<String>,
}

impl AgentRun<'_> {
    fn cargo_target(&self, mode: Mode) -> Result<Option<std::path::PathBuf>, Error> {
        if mode == Mode::ReadOnly {
            return Ok(None);
        }
        let path = self.inner.worker_cache(&self.entry.job.ws)?.join("target");
        #[cfg(windows)]
        let path = crate::windows::native_path(&path);
        Ok(Some(path))
    }

    fn provider(&self) -> ModelProvider {
        self.entry.agent.as_ref().and_then(|agent| agent.selection.as_ref())
            .map_or(ModelProvider::Openai, |selection| selection.provider)
    }

    fn attachments(&self) -> Vec<(&crate::AgentAttachment, std::path::PathBuf)> {
        let directory = self.inner.store.job(self.entry);
        self.settings().0.attachments.iter().enumerate().map(|(index, file)| {
            let path = file.path(&directory, index);
            #[cfg(windows)]
            let path = crate::windows::native_path(&path);
            (file, path)
        }).collect()
    }

    fn settings(&self) -> (&AgentRequest, &str) {
        let entry = self.entry.agent.as_ref().expect("agent job");
        (&entry.request, &entry.model)
    }

    pub(crate) fn next(
        &self,
        previous: Option<AgentCommandResult>,
    ) -> Result<Option<AgentCommand>, Error> {
        let mut runtime = self.inner.lock()?;
        let job = &self.entry.job.id;
        let mut state = runtime.state.clone();
        let workspace = state.workspaces[&self.entry.job.ws].clone();
        let saved = agent_mut(&mut state, job);
        let mut continue_job = self.stop.reason().is_none();
        if let Some(result) = previous {
            let reason = result.reason.as_deref().unwrap_or("command ended");
            if saved.inputs[&result.command].1 == InputDelivery::Accepted {
                saved.delivery(
                    result.command,
                    InputDelivery::Undelivered {
                        reason: reason.into(),
                    },
                );
            }
            saved.close_questions(reason);
            continue_job &= result.end == JobEnd::Exit(0);
            saved.complete(result);
        }
        let command = if let (true, Some((id, text))) = (continue_job, saved.next_instruction()) {
            let mut text = text.to_owned();
            if id.0 == 1 && !saved.request.attachments.is_empty() {
                let files: Vec<_> = self.attachments().into_iter().map(|(file, path)| {
                    serde_json::json!({"name":file.name, "media_type":file.media_type, "path":path})
                }).collect();
                text.push_str("\n\nJob input files (paths on this host): ");
                text.push_str(&serde_json::Value::Array(files).to_string());
            }
            let grant = saved.permissions;
            let denied = allowed(&workspace.workspace, grant.permissions)
                .and_then(|()| self.inner.agent_execution(
                    &workspace, saved.request.adapter, grant.permissions.mode, saved.directory_job.as_ref(),
                ))
                .err()
                .map(|error| error.to_string());
            saved.active = Some((id, grant));
            saved.events.push(AgentEvent::CommandStarted {
                command: id,
                permissions: grant,
            });
            Some(AgentCommand {
                id,
                text,
                grant,
                denied,
            })
        } else {
            saved.finishing = true;
            None
        };
        self.inner.commit(&mut runtime, state)?;
        Ok(command)
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn rate_limits(
        &self, command: AgentInputId, limits: fuzukue_server_protocol::rate_limits::RateLimits,
    ) -> Result<(), Error> {
        if limits.windows.is_empty() {
            return Ok(());
        }
        self.native(AgentEvent::Native {
            command,
            method: "toryo/rate_limits".into(),
            details: serde_json::to_value(limits).expect("serializable rate limits"),
        })
    }

    pub(crate) fn native(&self, event: AgentEvent) -> Result<(), Error> {
        // Persist a single event before making its cursor observable. Every
        // other mutation checkpoints this tail with the full state.
        let mut runtime = self.inner.lock()?;
        let job = &self.entry.job.id;
        let saved = agent_mut(&mut runtime.state, job);
        if let Err(error) = self.inner.store.append_native(job, saved.events.len(), &event) {
            // Do not append anything after a possibly partial record.
            runtime.storage_fault = true;
            self.inner.notify_changed();
            return Err(error);
        }
        saved.events.push(event);
        self.inner.notify_changed();
        Ok(())
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn record_codex_thread(&self, id: &str) -> Result<(), Error> {
        self.update(|saved| saved.codex_thread_id = Some(id.to_owned()))
    }

    #[cfg(any(unix, windows))]
    pub(crate) fn record_claude_session(&self, id: &str) -> Result<(), Error> {
        self.update(|saved| saved.claude_session_id = Some(id.to_owned()))
    }

    #[cfg(any(unix, windows))]
    fn record_conversation_recovery(
        &self,
        command: AgentInputId,
        source: &JobId,
        fallback_reason: Option<&str>,
    ) -> Result<(), Error> {
        self.native(AgentEvent::Native {
            command,
            method: "toryo/conversation_recovery".into(),
            details: serde_json::json!({
                "interruptedJob": source,
                "outcome": if fallback_reason.is_some() { "fresh" } else { "resumed" },
                "reason": fallback_reason,
            }),
        })
    }

    pub(crate) fn delivered(&self, input: AgentInputId) -> Result<(), Error> {
        self.update(|saved| saved.delivery(input, InputDelivery::Delivered))
    }

    #[cfg(any(unix, windows))]
    fn pending_steer(&self, command: AgentInputId) -> Result<Option<(AgentInputId, String)>, Error> {
        let runtime = self.inner.lock()?;
        let entry = &runtime.state.jobs[&self.entry.job.id];
        let saved = agent(entry)?;
        let Some((id, text)) = saved.next_instruction() else {
            return Ok(None);
        };
        // Never jump an earlier ordinary instruction, carry a new permission
        // revision into an old process, or steer a job that is stopping.
        if !matches!(saved.inputs[&id].0, AgentInput::Steer { .. })
            || entry.job.state != JobState::Running || runtime.shutting_down
            || saved.active != Some((command, saved.permissions))
            || !saved.questions.is_empty() || self.stop.reason().is_some()
        {
            return Ok(None);
        }
        let workspace = &runtime.state.workspaces[&entry.job.ws];
        let grant = saved.permissions.permissions;
        if allowed(&workspace.workspace, grant).is_err()
            || self.inner.agent_execution(
                workspace, saved.request.adapter, grant.mode, saved.directory_job.as_ref(),
            ).is_err()
        {
            // Recheck in the normal queue, which can report changed conditions.
            return Ok(None);
        }
        Ok(Some((id, text.to_owned())))
    }

    pub(crate) fn question(
        &self,
        command: AgentInputId,
        method: String,
        details: serde_json::Value,
    ) -> Result<AgentInputId, Error> {
        self.update(|saved| {
            let id = saved.allocate();
            let question = AgentQuestion {
                id,
                command,
                method,
                details,
            };
            saved.questions.insert(id, question.clone());
            saved.events.push(AgentEvent::Question { question });
            id
        })
    }

    pub(crate) fn answer(
        &self,
        question: AgentInputId,
    ) -> Result<Option<(AgentInputId, AgentInput)>, Error> {
        let runtime = self.inner.lock()?;
        let saved = agent(&runtime.state.jobs[&self.entry.job.id])?;
        Ok(saved
            .answer_for(question)
            .map(|id| (id, saved.inputs[&id].0.clone())))
    }

    pub(crate) fn resolve(
        &self,
        question: AgentInputId,
        delivered: Option<AgentInputId>,
    ) -> Result<(), Error> {
        self.update(|saved| {
            let reason = delivered
                .is_none()
                .then(|| "The agent closed the request before accepting an answer".to_owned());
            if let Some(id) = delivered {
                saved.delivery(id, InputDelivery::Delivered);
            } else if let Some(id) = saved.answer_for(question) {
                saved.delivery(
                    id,
                    InputDelivery::Undelivered {
                        reason: reason.clone().expect("no delivery"),
                    },
                );
            }
            saved.questions.remove(&question);
            saved
                .events
                .push(AgentEvent::QuestionClosed { question, reason });
        })
    }

    fn update<T>(&self, op: impl FnOnce(&mut AgentEntry) -> T) -> Result<T, Error> {
        let mut runtime = self.inner.lock()?;
        let mut state = runtime.state.clone();
        let result = op(agent_mut(&mut state, &self.entry.job.id));
        self.inner.commit(&mut runtime, state)?;
        Ok(result)
    }
}
