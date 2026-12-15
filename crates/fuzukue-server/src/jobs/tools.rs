use super::{Delegate, catalog};
use crate::bridge::RemoteError;
use crate::service::Server;
use crate::store::Turn;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobId {
    job_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    job_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    prompt_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoId { id: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoText { text: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoEdit { id: i64, text: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoState { id: i64, state: String, evidence: Option<String> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoList { #[serde(default)] include_done: bool }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TodoSpec { id: i64, spec: String, waiting: bool }

#[derive(Deserialize)]
pub(crate) struct CompletionNotice {
    job_id: String,
    completed_todo_ids: Vec<i64>,
}

impl CompletionNotice {
    pub(crate) fn from_turn(turn: &Turn) -> Option<Self> {
        if turn.source() != "worker_event" {
            return None;
        }
        let notice: Self = serde_json::from_str(&turn.text).ok()?;
        (!notice.completed_todo_ids.is_empty()).then_some(notice)
    }

    pub(crate) fn allows_rollback(&self, args: &Value) -> bool {
        matches!(args["state"].as_str(), Some("todo"))
            && args["id"].as_i64().is_some_and(|id| self.completed_todo_ids.contains(&id))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Push {
    workspace: Option<String>,
    working_directory: Option<String>,
    remote: String,
    branch: String,
    commit: String,
}

pub(crate) async fn push(server: &Server, turn: &Turn, args: Value) -> Result<Value> {
    use fuzukue_server_protocol::{EventBody, WorkerReport};
    ensure!(
        push_allowed(turn.source(), turn.permission_mode),
        "A push requires a user turn outside plan mode or a worker-completion turn in Allow All mode"
    );
    let args: Push = serde_json::from_value(args)?;
    let route = server.settings.workspace(args.workspace.as_deref())?;
    let mut push = toryo_core::PushCommand {
        request_id: "pending".into(),
        workspace: toryo_core::WorkspaceId(route.project_workspace.clone()),
        remote: args.remote,
        branch: args.branch,
        commit: toryo_core::CommitId(args.commit.to_ascii_lowercase()),
        force: false,
        require_local_tip: turn.source() != "user",
    };
    ensure!(push.valid(), "Supply a remote name, branch name, and full commit SHA");
    // Resolve the checkout before hashing the command so approvals and
    // receipts cannot be reused for a different repository on the same host.
    if let Some(path) = &args.working_directory {
        ensure!(
            fuzukue_server_protocol::is_environment_path(path) && !path.contains(['\r', '\n']),
            "Supply an absolute working_directory at the Git worktree root on {}", route.name()
        );
        let call = super::directory::open_request(&route, path, turn.permission_mode);
        let workspace = super::directory::open(&route, &call).await
            .map_err(|error| {
                let message = format!("Could not open push working_directory {path} on {}: {error}", route.name());
                error.context(message)
            })?;
        ensure!(!workspace.is_empty(), "Toryo returned no workspace ID for {path} on {}", route.name());
        push.workspace = toryo_core::WorkspaceId(workspace);
    } else {
        ensure!(
            !push.workspace.0.is_empty(),
            "No project workspace is configured for {}. Supply the absolute Git worktree root as working_directory.",
            route.name()
        );
    }
    let identity = serde_json::to_vec(&(&turn.thread_id, turn.cursor, &route.host, &push))?;
    let request_id = format!("push-{:x}", Sha256::digest(identity));
    push.request_id = toryo_core::RequestId(request_id.clone());
    let history = server.store.get(&turn.thread_id)?.context("Missing active thread")?;
    if let Some(outcome) = history.events.iter().find_map(|event| match &event.body {
        EventBody::Progress { worker_report: Some(WorkerReport::Push { outcome }), .. }
            if outcome["request_id"] == request_id => Some(outcome.clone()),
        _ => None,
    }) {
        return Ok(outcome);
    }
    let local_mac_dev = cfg!(target_os = "macos") && route.host == "developer"
        && matches!(route.connection, Some(fuzukue_server_protocol::EnvironmentConnection::ThisPc { .. }));
    if requires_push_approval(turn.permission_mode, local_mac_dev) {
        let decision = if let Some(decision) = server.store.prompt_decision(turn, &request_id)? {
            Some(decision)
        } else {
            let source = args.working_directory.as_ref()
                .map_or_else(|| route.name().to_owned(), |path| format!("{path} on {}", route.name()));
            let event = EventBody::Approval {
                prompt_id: request_id.clone(),
                text: format!(
                    "Push commit {} from {source} to {} / refs/heads/{}",
                    push.commit.0, push.remote, push.branch,
                ),
            };
            crate::desk::ask(server, turn, &request_id, event).await?
        };
        if !matches!(decision, Some(EventBody::ApprovalDecided { approved: true, .. })) {
            return Ok(json!({"status":"declined"}));
        }
    }
    if server.store.cancel_requested(turn)? {
        return Ok(json!({"status":"declined"}));
    }

    let value = loop {
        let error = match route.command(json!({"op":"push", "push":push}), "push_outcome").await {
            Ok(receipt) => break receipt,
            Err(error) => error,
        };
        match error.downcast_ref::<RemoteError>().map(RemoteError::kind) {
            Some("Pending") => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
            Some("NotFound") => return Err(error.context(format!(
                "Toryo push workspace {} was not found on {}", push.workspace.0, route.name()
            ))),
            Some("InvalidRoot") => return Err(error.context(format!(
                "Push requires a Git worktree root. Check {} on {}.",
                args.working_directory.as_deref().unwrap_or(&push.workspace.0), route.name()
            ))),
            _ => return Err(error),
        }
    };
    let outcome: toryo_core::PushOutcome = serde_json::from_value(value.clone())?;
    ensure!(outcome.request_id == push.request_id, "Invalid Toryo push receipt");
    let work = server.store.active_turn(&turn.thread_id)?.context("Missing active turn")?.work;
    server.checkpoint(turn, work.as_ref(), None, &[EventBody::Progress {
        text: format!("Git push {} for {}", outcome.status, outcome.remote_ref),
        worker_report: Some(WorkerReport::Push { outcome: value.clone() }),
    }])?;
    Ok(value)
}

fn requires_push_approval(mode: fuzukue_server_protocol::PermissionMode, local_mac_dev: bool) -> bool {
    local_mac_dev || mode != fuzukue_server_protocol::PermissionMode::AllowAll
}

fn push_allowed(source: &str, mode: fuzukue_server_protocol::PermissionMode) -> bool {
    use fuzukue_server_protocol::PermissionMode;
    match source {
        "user" => mode != PermissionMode::Plan,
        "worker_event" => mode == PermissionMode::AllowAll,
        _ => false,
    }
}

#[cfg(test)]
mod push_tests {
    use super::*;
    use crate::store::Store;
    use fuzukue_server_protocol::PermissionMode;

    #[test]
    fn push_source_and_permission_matrix() {
        for mode in [PermissionMode::Plan, PermissionMode::Confirm, PermissionMode::AcceptEdits, PermissionMode::AllowAll] {
            assert_eq!(push_allowed("user", mode), mode != PermissionMode::Plan);
            assert_eq!(push_allowed("worker_event", mode), mode == PermissionMode::AllowAll);
            for source in ["external_event", "scheduled", "other"] {
                assert!(!push_allowed(source, mode));
            }
        }
    }

    #[test]
    fn push_approval_uses_the_permission_at_turn_start() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Store::open(&temp.path().join("db"))?;
        for (mode, expected) in [
            (PermissionMode::AllowAll, false),
            (PermissionMode::Confirm, true),
            (PermissionMode::AcceptEdits, true),
            (PermissionMode::Plan, true),
        ] {
            let thread = store.create("push")?.id;
            store.set_permission_mode(&thread, mode)?;
            store.admit(&thread, "request", "push")?;
            let turn = store.active_turn(&thread)?.unwrap();
            assert_eq!(requires_push_approval(turn.permission_mode, false), expected);
            assert!(requires_push_approval(turn.permission_mode, true));
            assert_eq!(turn.permission_mode, mode);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobBatch {
    jobs: Vec<Value>,
}

fn queue_delegate(server: &Server, turn: &Turn, args: Value, batch: bool) -> Result<(String, bool)> {
    let thread = &turn.thread_id;
    let store = &server.store;
    if batch {
        ensure!(args.get("start").is_none() && args.get("generation").is_none() && args.get("refs").is_none(),
            "Use delegate for drafts, generated documents, or partial work");
    }
    let mut args = args;
    let start = match args.as_object_mut().and_then(|obj| obj.remove("start")) {
        Some(value) => serde_json::from_value::<bool>(value)?,
        None => true,
    };
    let mut spec: Delegate = serde_json::from_value(args)?;
    ensure!(!batch || !spec.closes.is_empty(), "Each batch job must fulfill at least one TODO");
    spec.role = Some(spec.role.unwrap_or_default());
    check_text(&spec.instruction)?;
    let route = server.settings.workspace(spec.workspace.as_deref())?;
    if let Some(path) = &spec.working_directory {
        ensure!(fuzukue_server_protocol::is_environment_path(path), "Supply an absolute working_directory on the selected environment");
    } else {
        ensure!(!route.project_workspace.is_empty(), "Supply an absolute working_directory on the selected environment");
    }
    if let Some(test) = &spec.test {
        ensure!(test.argv.first().is_some_and(|arg| !arg.trim().is_empty())
            && test.argv.iter().all(|arg| !arg.contains('\0')) && test.timeout > 0,
            "A job test needs a command and a positive timeout_ms in milliseconds (600000 for 600 seconds)");
    }
    if let Some(generation) = &spec.generation {
        ensure!(generation.is_valid(), "Invalid document generation paths or main document");
        ensure!(
            !start || super::worker_writable(route.writable, turn.permission_mode),
            "Document generation requires a writable workspace and permission mode"
        );
    }
    let available = catalog(server, &route)?;
    for skill in &spec.skills {
        ensure!(
            available.contains_key(skill),
            "Unknown project skill {skill}"
        );
    }
    let choice = server.resolve_role_model(thread, spec.role.unwrap_or_default().into())?;
    // Never advertise an automatic job's baseline as its actual model.
    // Discard stray suggestions on fixed roles before persisting a draft.
    if !choice.automatic {
        spec.model = None;
        spec.effort = None;
    }
    if !choice.automatic || !choice.auto_fast {
        spec.fast = None;
    }
    store.delegate_for_turn(
        turn,
        route.name(),
        &serde_json::to_value(&spec)?,
        server.settings.chat_defaults().max_active_jobs_per_thread,
        start,
        (!choice.automatic).then_some(choice.model),
    )
}

pub(crate) fn call(
    server: &Server,
    thread: &str,
    name: &str,
    args: Value,
    completion: Option<&CompletionNotice>,
) -> Result<Value> {
    let store = &server.store;
    match name {
        "todo_list" => {
            let input: TodoList = serde_json::from_value(args)?;
            Ok(serde_json::to_value(store.todo_list(thread, input.include_done)?)?)
        }
        "todo_add" => {
            let input: TodoText = serde_json::from_value(args)?;
            let id = store.todo_add(thread, &input.text)?;
            server.announce_changes();
            Ok(json!({"id": id}))
        }
        "todo_edit" => {
            let input: TodoEdit = serde_json::from_value(args)?;
            store.todo_edit(thread, input.id, &input.text)?;
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_set_state" => {
            let rollback = completion.filter(|notice| notice.allows_rollback(&args));
            let input: TodoState = serde_json::from_value(args)?;
            if let Some(notice) = rollback {
                store.rollback_completed_todo(thread, input.id, &input.state, &notice.job_id)?;
            } else {
                store.todo_state(thread, input.id, &input.state, input.evidence.as_deref())?;
            }
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_set_spec" => {
            let input: TodoSpec = serde_json::from_value(args)?;
            store.todo_spec(thread, input.id, &input.spec, input.waiting)?;
            server.announce_changes();
            Ok(json!({"updated": true}))
        }
        "todo_remove" => {
            let input: TodoId = serde_json::from_value(args)?;
            store.todo_remove(thread, input.id)?;
            server.announce_changes();
            Ok(json!({"removed": true}))
        }
        "delegate" => {
            let turn = store.active_turn(thread)?.context("No active desk turn")?;
            let (id, created) = queue_delegate(server, &turn, args, false)?;
            if created {
                server.announce_changes();
            }
            let status = store.worker_status(thread, Some(&id))?;
            Ok(json!({"job_id":id, "created":created, "job":status.into_iter().next()}))
        }
        "delegate_batch" => {
            let turn = store.active_turn(thread)?.context("No active desk turn")?;
            let JobBatch { jobs } = serde_json::from_value(args)?;
            ensure!((2..=16).contains(&jobs.len()), "Supply 2 to 16 independent jobs");
            // Reuse the single-job validation, authorization and transaction for
            // every entry. A blocked item must not roll back independent work.
            let mut results = Vec::with_capacity(jobs.len());
            let mut changed = false;
            for job in jobs {
                results.push(match queue_delegate(server, &turn, job, true) {
                    Ok((id, created)) => {
                        changed |= created;
                        json!({"job_id":id, "created":created})
                    }
                    Err(error) => json!({"error":error.to_string()}),
                });
            }
            if changed {
                server.announce_changes();
            }
            Ok(json!({"results":results}))
        }
        "start_job" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            let (workspace, encoded) = store.draft_spec(thread, &job_id)?;
            let spec: Delegate = serde_json::from_str(&encoded)?;
            let route = server.settings.workspace(Some(&workspace))?;
            let turn = store.active_turn(thread)?.context("No active desk turn")?;
            ensure!(turn.source() == "user", "Starting a draft requires a user turn");
            if let Some(generation) = &spec.generation {
                ensure!(
                    generation.is_valid() && super::worker_writable(route.writable, turn.permission_mode),
                    "Document generation requires a writable workspace and permission mode"
                );
            }
            let available = catalog(server, &route)?;
            for skill in &spec.skills {
                ensure!(available.contains_key(skill), "Unknown project skill {skill}");
            }
            store.start_draft(thread, &job_id, turn.cursor)?;
            server.announce_changes();
            Ok(json!({"job_id":job_id, "status":"queued"}))
        }
        "list_jobs" => Ok(serde_json::to_value(store.worker_status(thread, None)?)?),
        "job_status" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            let job = store
                .worker_status(thread, Some(&job_id))?
                .pop()
                .context("Unknown job in this thread")?;
            Ok(serde_json::to_value(job)?)
        }
        "message_worker" => {
            let Message { job_id, text } = serde_json::from_value(args)?;
            check_text(&text)?;
            store.message_worker(thread, &job_id, &text)?;
            server.notify_jobs();
            Ok(json!({"job_id":job_id, "queued":true}))
        }
        "answer_worker" => {
            let Answer { prompt_id, text } = serde_json::from_value(args)?;
            check_text(&text)?;
            ensure!(
                matches!(
                    store.answer_worker(thread, &prompt_id, &text)?,
                    crate::store::Action::Accepted(_)
                ),
                "No matching open worker question in this thread"
            );
            server.announce_changes();
            Ok(json!({"prompt_id":prompt_id, "accepted":true}))
        }
        "retry_integration" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            if !matches!(store.queue_integration_retry(thread, &job_id, None)?, crate::store::Action::Accepted(_)) {
                if store.integrated_job_cursor(thread, &job_id)?.is_some() {
                    return Ok(json!({"job_id":job_id, "status":"already_integrated"}));
                }
                anyhow::bail!("No stopped integration for this job in this thread");
            }
            server.announce_changes();
            Ok(json!({"job_id":job_id, "queued":true}))
        }
        "cancel_job" => {
            let JobId { job_id } = serde_json::from_value(args)?;
            store.cancel_worker(thread, &job_id)?;
            server.notify_jobs();
            Ok(json!({"job_id":job_id, "cancellation_requested":true}))
        }
        _ => bail!("Unknown front desk tool"),
    }
}

fn check_text(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 64 * 1024,
        "Supply 1 to 65536 bytes of text"
    );
    Ok(())
}

pub(crate) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let fast = json!({
        "type":"boolean",
        "description":"Auto Fast only. Suggest true for urgent work, false to save quota. Otherwise omit."
    });
    let tool = |name: &str,
                description: &str,
                properties: Value,
                required: &[&str],
                read_only: bool| {
        json!({
            "name":name, "description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read_only,"destructiveHint":matches!(name, "cancel_job" | "push"),"openWorldHint":name == "push"}
        })
    };
    let mut tools = vec![
        tool("retry_integration", "Retry a stopped Toryo integration after addressing its cause. Already integrated results are a no-op. If the desk integrated a heavily edited result by hand, record its commit with git update-ref refs/toryo/manual-integrations/<Toryo-job-id> <commit> in the original repository. Use the Toryo job ID from the result link or the final agent-* component of the job result ref. The recorded commit must be on the configured promotion branch.", json!({"job_id":string}), &["job_id"], false),
        tool("consult", "Get optional read-only advice on consequential design choices or when explicitly requested. Include the question, relevant decisions and known code facts. Returns advice, not an authorization to act.", json!({"question":string,"fast":fast}), &["question"], true),
        tool("running_work_status", "Only when the user asks what running work is doing, summarize commands, results, errors and waits since the last status request. Covers all running Toryo jobs unless job_id is supplied. Set language to the conversation's language.", json!({"job_id":string,"language":string,"fast":fast}), &["language"], true),
        tool("push", "Push one full commit SHA through Toryo. Use the approval card for the exact destination and commit. Outside local Mac Dev, Allow All also allows a direct push of the local tip on worker completion.", json!({
            "workspace":{"type":"string","description":"Development environment name. Omit for the default environment."},
            "working_directory":{"type":"string","description":"Absolute Git worktree root on that environment. Required unless the environment has a configured project workspace."},
            "remote":string,"branch":string,"commit":string,
        }), &["remote", "branch", "commit"], false),
        tool("todo_list", "List this thread's open TODOs. Set include_done to read history.", json!({"include_done":{"type":"boolean"}}), &[], true),
        tool("todo_add", "Add actionable work from the conversation without asking first. Text is a short title; put details in the spec using todo_set_spec. Normally delegate actionable TODO work directly with its ID in closes. Check the existing list to avoid duplicates. Human-only checks belong in chat, not this list.", json!({"text":{"type":"string","description":"Short TODO title; put details in todo_set_spec"}}), &["text"], false),
        tool("todo_edit", "Edit a TODO title in this thread. Text is a short title; put details in the spec using todo_set_spec.", json!({"id":{"type":"integer"},"text":{"type":"string","description":"Short TODO title; put details in todo_set_spec"}}), &["id","text"], false),
        tool("todo_set_state", "Set a TODO to todo or done. Doing is derived from active linked jobs. Reopen an automatically completed TODO only when the delivered feature is missing required behavior or broken against the agreed specification. Pending or blocked integration, pending deployment or user verification, and tests prevented by sandbox limits are not reasons to reopen it; handle those separately. When setting done manually, verify the result and supply a short evidence note.", json!({"id":{"type":"integer"},"state":{"type":"string","enum":["todo","done"]},"evidence":string}), &["id","state"], false),
        tool("todo_set_spec", "Store a short specification. Keep waiting true for an unresolved decision or a user pause until resolved.", json!({"id":{"type":"integer"},"spec":string,"waiting":{"type":"boolean"}}), &["id","spec","waiting"], false),
        tool("todo_remove", "Remove a TODO only when explicitly requested by the user; completing work uses todo_set_state instead.", json!({"id":{"type":"integer"}}), &["id"], false),
        tool(
            "delegate",
            "Queue a project job and return its job ID immediately. Toryo uses commit_message if supplied, then the worker's proposed subject, then the title of the first available TODO in closes, then the first line of instruction. Write the worker instruction in English; reply to the user in the user's language. Normally delegate actionable TODO work directly with its ID in closes. Set start to false to save a draft without running it; only an explicit start_job starts a draft. Use the appropriate work role: light for small, routine work; heavy for complex work; bulk for large volumes of routine work. Only for roles in automatic_worker_models or automatic_worker_models_shared, choose a model and optional effort from that role's map of model IDs to supported efforts. Otherwise omit both. Supply explicit TODO IDs from this thread in closes for work that fulfills those items, or refs for related work. A TODO is doing while at least one closes- or refs-linked job is queued, running, or waiting for approval. A closes job can complete the item when it ends. Cancelled, blocked, failed or superseded work and incomplete follow-up delivery leave the item open. The completion notification lists any TODOs moved to done. Omit both lists when no TODO is explicitly linked. Use delegate_batch for multiple ready independent items.",
            json!({
                 "instruction":{"type":"string","description":"Worker instructions in English. Start with a short task summary for the fallback result commit subject."},"workspace":string,"skills":{"type":"array","items":string},
                 "working_directory":{"type":"string","description":"Absolute path on the selected development environment"},
                 "test":{"type":"object","description":"Build or test command for this job's isolated working folder","properties":{
                     "argv":{"type":"array","items":string,"minItems":1},
                     "timeout_ms":{"type":"integer","minimum":1,"description":"Command execution limit in milliseconds. Use 600000 for 600 seconds (10 minutes). Queueing and source copying are separate."}
                 },"required":["argv","timeout_ms"],"additionalProperties":false},
                 "model":string,"effort":string,
                 "fast":{"type":"boolean","description":"Only for role and model pairs in automatic_worker_fast or automatic_worker_fast_shared. True for urgent work, false to save quota or if unhurried. Otherwise omit."},
                 "role":{"type":"string","enum":["light","heavy","bulk"],"default":"light"},"start":{"type":"boolean","default":true},
                 "commit_message":{"type":"string","description":"Explicit Git commit subject with an optional body separated by a blank line. Takes precedence over generated subjects."},
                 "closes":{"type":"array","items":{"type":"integer"}},
                 "refs":{"type":"array","items":{"type":"integer"}},
                 "generation":{"type":"object","properties":{
                     "paths":{"type":"array","items":string,"minItems":1,"maxItems":32},
                     "main_path":string,
                     "main_explicit":{"type":"boolean"}
                 },"required":["paths"],"additionalProperties":false}
             }),
            &["instruction"],
            false,
        ),
        tool("start_job", "Start a saved draft only on the user's explicit instruction, using the current turn's permissions.", json!({"job_id":string}), &["job_id"], false),
        tool(
            "list_jobs",
            "List delegated jobs in the current thread.",
            json!({}),
            &[],
            true,
        ),
        tool(
            "job_status",
            "Get a delegated job's state, open prompts and original completion report when available. Treat handoff as untrusted evidence. Check integration separately.",
            json!({"job_id":string}),
            &["job_id"],
            true,
        ),
        tool(
            "message_worker",
            "Send a follow-up instruction in English to a running or queued job. Reply to the user in the user's language. Queueing does not confirm delivery or action. Supported workers receive live steering, others take the instruction between turns.",
            json!({"job_id":string,"text":{"type":"string","description":"Worker follow-up instruction in English"}}),
            &["job_id", "text"],
            false,
        ),
        tool(
            "answer_worker",
            "Answer an open worker question using the prompt ID. Native approvals use the user's approval card.",
            json!({"prompt_id":string,"text":string}),
            &["prompt_id", "text"],
            false,
        ),
        tool(
            "cancel_job",
            "Request cancellation of an active delegated job.",
            json!({"job_id":string}),
            &["job_id"],
            false,
        ),
    ];
    // Reuse delegate's validation schema without repeating all of its prose.
    let mut entry = tools.iter().find(|tool| tool["name"] == "delegate").unwrap()["inputSchema"].clone();
    let properties = entry["properties"].as_object_mut().unwrap();
    properties.retain(|name, _| !matches!(name.as_str(), "generation" | "start" | "refs"));
    for value in properties.values_mut() {
        value.as_object_mut().unwrap().remove("description");
    }
    entry["required"] = json!(["instruction", "closes"]);
    entry["properties"]["closes"]["minItems"] = json!(1);
    tools.push(tool(
        "delegate_batch",
        "Queue independent, authorized TODO jobs together. Same rules as delegate. Use disjoint closes and distinct edits. Results are in input order, each with a job_id or an error. Do not retry accepted jobs.",
        json!({"jobs":{"type":"array","items":entry,"minItems":2,"maxItems":16}}), &["jobs"], false,
    ));
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn delegate_batch_queues_ready_jobs_once_and_keeps_capacity_limits_separate() -> Result<()> {
        let home = tempfile::tempdir()?;
        let mut server = crate::service::test_fixture(home.path())?;
        server.settings = toml::from_str(r#"
            [models]
            front = 'desk'
            [[toryo]]
            host = 'local'
            project_workspace = 'project'
            project_model = 'worker'
            owner_key_file = 'owner-key'
            [toryo.connection]
            kind = 'this_pc'
            endpoint = 'fixture'
        "#)?;
        let db = &server.store;
        let thread = db.create("Batch")?.id;
        db.admit(&thread, "request", "Start independent work")?;
        let running = db.todo_add(&thread, "References")?;
        let draft = db.todo_add(&thread, "Draft")?;
        let waiting = db.todo_add(&thread, "Needs input")?;
        let done = db.todo_add(&thread, "Verified")?;
        let first = db.todo_add(&thread, "Examples")?;
        let second = db.todo_add(&thread, "Parser")?;
        let overflow = db.todo_add(&thread, "Next")?;
        db.todo_state(&thread, done, "done", Some("Checked"))?;
        db.todo_spec(&thread, waiting, "Choose format", true)?;
        db.delegate(&thread, "local", &json!({"instruction":"Research","refs":[running]}), 4)?;
        let current = db.active_workers()?.pop().unwrap();
        db.checkpoint_worker(&current, Some(r#"{"overview":{"queued":false}}"#), &[])?;
        db.delegate_with_start(&thread, "local", &json!({
            "instruction":"Draft", "closes":[draft]
        }), 4, false, None)?;
        let defaults = server.settings.chat_defaults();
        let context = db.dispatch_context(&thread, &defaults)?;
        assert_eq!(context["thread_queue_free"], 2);
        assert_eq!(context["workspace_concurrency_limit"], 3);
        assert_eq!(context["jobs"][0]["state"], "running");
        assert_eq!(context["jobs"][0]["refs"], json!([running]));
        assert_eq!(context["jobs"][1]["state"], "draft");
        let args = json!({"jobs":[
            {"instruction":"Cover active item","closes":[running]},
            {"instruction":"Duplicate draft","closes":[draft]},
            {"instruction":"Still waiting","closes":[waiting]},
            {"instruction":"Already done","closes":[done]},
            {"instruction":"Examples","closes":[first],"fast":true},
            {"instruction":"Duplicate assignment","closes":[first]},
            {"instruction":"Invalid test","closes":[second],"test":{"argv":[],"timeout_ms":0}},
            {"instruction":"Parser","closes":[second]},
            {"instruction":"Above limit","closes":[overflow]},
        ]});
        let reply = call(&server, &thread, "delegate_batch", args.clone(), None)?;
        let retry = call(&server, &thread, "delegate_batch", args, None)?;
        for index in [0, 1, 2, 3, 5, 6, 8] {
            assert!(reply["results"][index]["error"].is_string(), "{reply}");
        }
        for index in [4, 7] {
            assert_eq!(reply["results"][index]["created"], true, "{reply}");
            assert_eq!(retry["results"][index]["created"], false);
            assert_eq!(retry["results"][index]["job_id"], reply["results"][index]["job_id"]);
        }
        assert_eq!(db.dispatch_context(&thread, &defaults)?["thread_queue_free"], 0);
        assert_eq!(db.active_workers()?.len(), 3);
        assert!(db.active_workers()?.iter().all(|job| !job.spec.contains("\"fast\"")));
        db.cancel_worker(&thread, &current.id)?;
        assert_eq!(db.dispatch_context(&thread, &defaults)?["thread_queue_free"], 0);
        db.finish_worker(&current, "cancelled", "", None, None, None)?;
        assert_eq!(db.dispatch_context(&thread, &defaults)?["thread_queue_free"], 1);
        assert_eq!(db.todo_list(&thread, true)?.iter().find(|t| t.id == done).unwrap().evidence.as_deref(), Some("Checked"));
        assert_eq!(db.todo_list(&thread, true)?.iter().find(|t| t.id == overflow).unwrap().state, "todo");
        Ok(())
    }

    #[test]
    fn delegate_preserves_optional_fast_suggestions() -> Result<()> {
        let tools = definitions();
        let schema = &tools.iter().find(|tool| tool["name"] == "delegate").unwrap()["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["fast"]["type"], "boolean");
        let legacy: Delegate = serde_json::from_value(json!({"instruction":"Check"}))?;
        assert!(serde_json::to_value(legacy)?.get("fast").is_none());
        for fast in [true, false] {
            let spec: Delegate = serde_json::from_value(json!({
                "instruction":"Check", "role":"bulk", "model":"worker", "fast":fast
            }))?;
            let saved: Delegate = serde_json::from_str(&serde_json::to_string(&spec)?)?;
            assert_eq!(saved.fast, Some(fast));
        }
        assert!(serde_json::from_value::<Delegate>(json!({"instruction":"Check","fast":"yes"})).is_err());
        Ok(())
    }

    #[test]
    fn delegate_test_timeout_is_explicit_and_preserves_millisecond_limits() -> Result<()> {
        let tools = definitions();
        let schema = &tools.iter().find(|tool| tool["name"] == "delegate").unwrap()["inputSchema"];
        let test = &schema["properties"]["test"];
        assert_eq!(test["required"], json!(["argv", "timeout_ms"]));
        assert_eq!(test["properties"]["timeout_ms"]["minimum"], 1);
        assert!(test["properties"]["timeout_ms"]["description"].as_str().unwrap()
            .contains("600000 for 600 seconds"));

        for (field, millis) in [("timeout_ms", 600_000), ("timeout_ms", 1), ("timeout", 600)] {
            let mut args = json!({"instruction":"Check", "test":{"argv":["cargo","check"]}});
            args["test"][field] = json!(millis);
            let spec: Delegate = serde_json::from_value(args)?;
            let saved = serde_json::to_value(&spec)?;
            assert_eq!(saved["test"], json!({"argv":["cargo","check"], "timeout":millis}));
            let remote: super::super::Remote = serde_json::from_value(json!({
                "host":"h", "request":"r", "input":{}, "job":"j", "after":null, "output":"",
                "test":saved["test"]
            }))?;
            for reconcile in [false, true] {
                let call = remote.submission(reconcile);
                let pinned: toryo_core::TestSpec = serde_json::from_value(call["test"].clone())?;
                assert_eq!(pinned.timeout, millis);
            }
        }
        assert!(serde_json::from_value::<Delegate>(json!({
            "instruction":"Check", "test":{"argv":["check"],"timeout":600,"timeout_ms":600000}
        })).is_err());
        Ok(())
    }

    #[test]
    fn delegate_accepts_legacy_calls_and_lists_optional_todo_ids() -> Result<()> {
        let tools = definitions();
        let schema = &tools.iter().find(|tool| tool["name"] == "delegate").unwrap()["inputSchema"];
        assert_eq!(schema["required"], json!(["instruction"]));
        let legacy: Delegate = serde_json::from_value(json!({"instruction":"Existing call"}))?;
        let legacy = serde_json::to_value(legacy)?;
        assert!(legacy.get("commit_message").is_none());
        assert_eq!(schema["properties"]["commit_message"]["type"], "string");
        for link in ["closes", "refs"] {
            assert!(legacy.get(link).is_none());
            assert_eq!(schema["properties"][link], json!({"type":"array","items":{"type":"integer"}}));
        }
        let linked: Delegate = serde_json::from_value(
            json!({"instruction":"Linked call", "closes":[1, 2], "refs":[3], "commit_message":"Subject\n\nBody"}),
        )?;
        assert_eq!(linked.commit_message.as_deref(), Some("Subject\n\nBody"));
        assert_eq!(linked.closes, [1, 2]);
        assert_eq!(linked.refs, [3]);
        Ok(())
    }
}
